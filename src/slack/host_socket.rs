//! Socket Mode transport for hosts which own queue admission and policy.
#[path = "host_thread.rs"]
mod thread;
use super::super::host_api::{
    SlackHostError as Error, SlackIdentity, SlackTextFiles, SlackWebApi, direct_channel, field,
    slack_host_timestamp,
};
use super::{Frame, SinkExt, Socket, StreamExt, WebSocketConfig, websocket};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
pub use thread::SlackThreadCommand;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

const FRAME_LIMIT: usize = 2 * 1024 * 1024;
const ACK_BUDGET: Duration = Duration::from_secs(2);
const RETIRE_BUDGET: Duration = Duration::from_secs(2);
const PRE_HELLO_IDLE: Duration = Duration::from_secs(30);
const SOCKET_IDLE: Duration = Duration::from_secs(90);

/// One Slack connection. The host owns retry/backoff and keeps its task and
/// one-use state across sessions. The connector owns upgrade, hello, liveness,
/// provenance, acknowledgement encoding, and Socket Mode reconnect signals.
pub struct SlackHostSocket {
    wire: Socket,
    identity: SlackIdentity,
    connection: Arc<()>,
    greeted: bool,
    usable: bool,
    idle_at: Instant,
    pong_at: Option<Instant>,
}

/// Why retirement was refused before writing a close frame. The original
/// socket is returned unchanged; this is not a replacement authorization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SlackHostRetireRefusal {
    Unusable,
    Unverified,
    OutstandingDelivery,
    PendingPong,
}

/// Witness of a normal peer WebSocket close and disposal of this local
/// transport only. It says nothing about host tasks, prior ACK delivery, or
/// whether Slack will retry an unacknowledged event.
#[derive(Debug)]
pub struct SlackHostRetired {
    _private: (),
}

/// A consuming transport-retirement outcome. An uncertain result never
/// includes a receipt or a reusable socket.
#[must_use = "only Retired witnesses local transport disposal after a normal peer close"]
#[non_exhaustive]
pub enum SlackHostRetirement {
    Retired(SlackHostRetired),
    Refused {
        socket: Box<SlackHostSocket>,
        reason: SlackHostRetireRefusal,
    },
    Unconfirmed,
}

#[non_exhaustive]
pub enum SlackHostFrame {
    Hello,
    Delivery(Box<SlackHostDelivery>),
    Disconnected,
}

/// An owned delivery awaiting a host decision. Drop it without ACK when the
/// work could not be queued. An ACK consumes the handle and never gets retried.
pub struct SlackHostDelivery {
    envelope_id: String,
    connection: Arc<()>,
    message: Option<SlackHostMessage>,
    files: Option<SlackTextFiles>,
    slash: Option<SlackHostSlash>,
    thread_command: Option<SlackThreadCommand>,
    interaction: Option<(Value, SlackIdentity)>,
    verified_app: bool,
    external_channel: bool,
}

/// Decoded Slack message. The host derives its replay key and reply route
/// from the original channel and timestamp coordinates.
pub struct SlackHostMessage {
    pub team_id: String,
    pub user: String,
    pub channel: String,
    pub channel_type: Option<String>,
    pub ts: String,
    pub thread_ts: Option<String>,
    pub text: String,
    pub mentioned: bool,
    explicit_mention: bool,
}

impl SlackHostMessage {
    /// Whether the provider payload contained the exact bot user's mention tag.
    pub fn explicit_mention(&self) -> bool {
        self.explicit_mention
    }
}

pub struct SlackHostSlash {
    pub channel: String,
    pub user: String,
    pub command: String,
    pub text: String,
    pub trigger: String,
}

pub struct SlackHostChoice {
    pub channel: String,
    pub user: String,
    pub thread: String,
    pub message: String,
    pub handle: String,
    pub installation: String,
}

/// A delivery acknowledged on its original connection. Only this boundary
/// releases file descriptors for authorized, independently scheduled work.
pub struct SlackHostAcknowledged {
    pub files: Option<SlackTextFiles>,
    thread_link: Option<(thread::SlackThreadLink, SlackIdentity)>,
}

impl SlackHostAcknowledged {
    /// Confirm a pasted slash-command link with the same Slack installation.
    /// Provider-authored message shortcuts need no lookup. A host must call
    /// this before acting on the candidate thread from a pasted link.
    pub async fn verify_thread_link(&self, api: &SlackWebApi<'_>) -> Result<(), Error> {
        let Some((link, identity)) = &self.thread_link else {
            return Ok(());
        };
        if !identity.belongs_to(api) {
            return Err(Error::Protocol(
                "Slack thread link belongs to another installation",
            ));
        }
        link.verify(api).await
    }
}

fn menu_nonce_is_valid(nonce: &str) -> bool {
    nonce.len() == 32 && nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Encode the Slack block ID that carries a verified ephemeral message's
/// thread. With no thread, only a provider D-channel ID is accepted.
pub fn slack_host_menu_block_id(
    prefix: &str,
    channel: &str,
    thread: &str,
    nonce: &str,
) -> Option<String> {
    let valid_route =
        slack_host_timestamp(thread) || (thread.is_empty() && direct_channel(channel));
    if !valid_route
        || !slack_host_id(channel)
        || !menu_nonce_is_valid(nonce)
        || prefix.is_empty()
        || prefix.len() > 128
        || !prefix.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return None;
    }
    Some(format!("{prefix}{thread}:{nonce}"))
}

impl SlackHostDelivery {
    pub fn message(&self) -> Option<&SlackHostMessage> {
        self.message.as_ref()
    }
    pub fn has_files(&self) -> bool {
        self.files.is_some()
    }
    pub fn has_verified_app(&self) -> bool {
        self.verified_app
    }
    pub fn is_externally_shared(&self) -> bool {
        self.external_channel
    }
    pub fn slash(&self) -> Option<&SlackHostSlash> {
        self.slash.as_ref()
    }

    /// Read the route from a verified shortcut or a same-channel slash link.
    /// A slash route still requires verification after acknowledgment.
    pub fn thread_command(&self) -> Option<&SlackThreadCommand> {
        self.thread_command.as_ref()
    }

    /// Parse a private select only for the configured menu namespace. The host
    /// must still match the exact pending receipt, actor, scope and one-use key.
    pub fn menu_choice(
        &self,
        action_id: &str,
        block_prefix: &str,
        handle_prefix: &str,
    ) -> Option<SlackHostChoice> {
        self.ephemeral_choice(block_prefix, handle_prefix, false, |action| {
            if action["type"] != "static_select" || action["action_id"] != action_id {
                return None;
            }
            field(&action["selected_option"], "value")
        })
    }

    /// Decode a private button with the exact namespace and its embedded
    /// handle. The host still binds the returned actor and message to a pending
    /// prompt and enforces expiry, authorization, and one-use selection.
    pub fn button_choice(
        &self,
        action_prefix: &str,
        block_prefix: &str,
        handle_prefix: &str,
    ) -> Option<SlackHostChoice> {
        self.ephemeral_choice(block_prefix, handle_prefix, true, |action| {
            let handle = field(action, "value")?;
            let action_id = field(action, "action_id")?
                .strip_prefix(action_prefix)?
                .strip_prefix(':')?;
            (action["type"] == "button" && action_id == handle).then_some(handle)
        })
    }

    fn ephemeral_choice(
        &self,
        block_prefix: &str,
        handle_prefix: &str,
        allow_direct: bool,
        selected: impl for<'a> FnOnce(&'a Value) -> Option<&'a str>,
    ) -> Option<SlackHostChoice> {
        let (body, identity) = self.interaction.as_ref()?;
        let app = identity.app_id()?;
        let container = &body["container"];
        if body["type"] != "block_actions"
            || body["api_app_id"] != app
            || body["team"]["id"] != identity.workspace_id()
            || body["is_enterprise_install"] == true
            || body["is_ext_shared_channel"] == true
            || container["type"] != "message"
            || container["is_ephemeral"] != true
        {
            return None;
        }
        let channel = field(container, "channel_id")?;
        if !slack_host_id(channel) || body["channel"]["id"] != channel {
            return None;
        }
        let message = field(container, "message_ts").filter(|id| slack_host_timestamp(id))?;
        let [action] = body["actions"].as_array()?.as_slice() else {
            return None;
        };
        // Slack can omit the message object for ephemeral actions. Bind the
        // thread to the block ID and refuse contradictions when it is present.
        let (thread, nonce) = field(action, "block_id")?
            .strip_prefix(block_prefix)?
            .split_once(':')?;
        let direct = allow_direct && thread.is_empty() && direct_channel(channel);
        if (!direct && !slack_host_timestamp(thread)) || !menu_nonce_is_valid(nonce) {
            return None;
        }
        for ptr in ["/container/thread_ts", "/message/thread_ts"] {
            if body
                .pointer(ptr)
                .is_some_and(|value| direct || value != thread)
            {
                return None;
            }
        }
        if body
            .pointer("/message/ts")
            .is_some_and(|value| value != message)
        {
            return None;
        }
        let handle = selected(action).filter(|handle| {
            handle.starts_with(handle_prefix) && handle.len() <= 64 && handle.is_ascii()
        })?;
        Some(SlackHostChoice {
            channel: channel.into(),
            user: field(&body["user"], "id")?.into(),
            thread: thread.into(),
            message: message.into(),
            handle: handle.into(),
            installation: format!(
                "{}:{app}:{}",
                identity.workspace_id(),
                identity.bot_user_id()
            ),
        })
    }
}

impl SlackWebApi<'_> {
    pub async fn connect_host_socket(
        &self,
        app_token: &str,
        identity: &SlackIdentity,
    ) -> Result<SlackHostSocket, Error> {
        if !identity.belongs_to(self) {
            return Err(Error::Credential("bot identity not verified"));
        }
        let url = self.discover_host_socket(app_token).await?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(FRAME_LIMIT))
            .max_frame_size(Some(FRAME_LIMIT));
        let wire = timeout(
            Duration::from_secs(15),
            websocket::connect(url.as_str(), Some(config)),
        )
        .await
        .map_err(|_| Error::Protocol("Slack socket connect timed out"))??;
        Ok(SlackHostSocket {
            wire,
            identity: identity.clone(),
            connection: Arc::new(()),
            greeted: false,
            usable: true,
            idle_at: Instant::now() + PRE_HELLO_IDLE,
            pong_at: None,
        })
    }
}

impl SlackHostSocket {
    /// Read through ignored frames. Safe to cancel while reaping host tasks:
    /// the idle deadline and any unfinished pong stay with the connection.
    pub async fn next(&mut self) -> Result<SlackHostFrame, Error> {
        self.next_with_activity(|| {}).await
    }

    /// Report connected-socket activity, including pings and unsupported
    /// traffic, to a host which tracks liveness separately from deliveries.
    /// `observe` runs synchronously; it must not block or dispatch work.
    pub async fn next_with_activity(
        &mut self,
        mut observe: impl FnMut(),
    ) -> Result<SlackHostFrame, Error> {
        let result = self.read(&mut observe).await;
        if result.is_err() || matches!(result, Ok(SlackHostFrame::Disconnected)) {
            self.usable = false;
        }
        result
    }

    async fn read(&mut self, observe: &mut impl FnMut()) -> Result<SlackHostFrame, Error> {
        if !self.usable {
            return Err(Error::Protocol("Slack socket is closed"));
        }
        loop {
            if let Some(deadline) = self.pong_at {
                timeout_at(deadline, self.wire.flush())
                    .await
                    .map_err(|_| Error::Protocol("Slack socket pong timed out"))?
                    .map_err(|_| Error::Protocol("Slack socket pong failed"))?;
                self.pong_at = None;
            }
            let frame = timeout_at(self.idle_at, self.wire.next())
                .await
                .map_err(|_| Error::Protocol("Slack socket went idle"))?;
            let Some(frame) = frame else {
                return Ok(SlackHostFrame::Disconnected);
            };
            let frame = frame.map_err(|_| Error::Protocol("Slack socket read failed"))?;
            if frame.is_close() {
                return Ok(SlackHostFrame::Disconnected);
            }
            if self.greeted {
                observe();
                self.idle_at = Instant::now() + SOCKET_IDLE;
            }
            if frame.is_ping() {
                // Tungstenite queues the corresponding pong on read.
                self.pong_at = Some(Instant::now() + ACK_BUDGET);
            }
            let Frame::Text(text) = frame else {
                continue;
            };
            let Ok(envelope) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            match envelope["type"].as_str() {
                Some("hello") => {
                    if self.identity.app_id().is_some_and(|app| {
                        envelope["connection_info"]["app_id"].as_str() != Some(app)
                    }) {
                        return Err(Error::Credential("app identity not verified"));
                    }
                    self.greeted = true;
                    self.idle_at = Instant::now() + SOCKET_IDLE;
                    return Ok(SlackHostFrame::Hello);
                }
                Some("disconnect") => return Ok(SlackHostFrame::Disconnected),
                _ => {}
            }
            if self.identity.app_id().is_some_and(|app| {
                !self.greeted
                    || (envelope["type"] == "events_api"
                        && envelope["payload"]["api_app_id"].as_str() != Some(app))
            }) {
                continue;
            }
            let Some(envelope_id) = field(&envelope, "envelope_id").filter(|id| id.len() <= 256)
            else {
                continue;
            };
            let message = decode_host_message(
                self.identity.workspace_id(),
                self.identity.bot_user_id(),
                &envelope,
            );
            let body = &envelope["payload"];
            let files = message
                .as_ref()
                .and_then(|_| SlackTextFiles::from_event(&body["event"]["files"], &self.identity));
            let verified_app = self.greeted && self.identity.app_id().is_some();
            let slash = verified_app
                .then(|| parse_slash(&self.identity, &envelope))
                .flatten();
            let thread_command = self
                .identity
                .app_id()
                .filter(|_| verified_app)
                .and_then(|app| {
                    thread::decode(
                        self.identity.workspace_id(),
                        app,
                        self.identity.bot_user_id(),
                        &envelope,
                        slash.is_some(),
                    )
                });
            let interaction = (verified_app && envelope["type"] == "interactive")
                .then(|| (body.clone(), self.identity.clone()));
            return Ok(SlackHostFrame::Delivery(Box::new(SlackHostDelivery {
                envelope_id: envelope_id.into(),
                connection: self.connection.clone(),
                message,
                files,
                slash,
                thread_command,
                interaction,
                verified_app,
                external_channel: body["is_ext_shared_channel"] == true,
            })));
        }
    }

    /// Retire a verified, locally idle transport using one bounded close
    /// handshake. A host must first stop admitting new deliveries and settle
    /// its own already-acknowledged work, including pending interactions. This
    /// API cannot inspect or attest that host state. It never surfaces,
    /// acknowledges, dispatches, retries, or replays application messages while
    /// closing; an unexpected application frame makes close unconfirmed. A
    /// dropped unacknowledged delivery can still be retried by Slack.
    ///
    /// A precondition refusal returns the unchanged socket. Once close is
    /// attempted, any timeout, transport failure, unexpected frame, abnormal
    /// close, or cancellation produces no receipt and no reusable socket.
    /// Only an explicit normal peer close is a successful local retirement;
    /// the transport is disposed before the receipt is returned.
    pub async fn retire(mut self) -> SlackHostRetirement {
        let reason = if !self.usable {
            Some(SlackHostRetireRefusal::Unusable)
        } else if !self.greeted || self.identity.app_id().is_none() {
            Some(SlackHostRetireRefusal::Unverified)
        } else if Arc::strong_count(&self.connection) != 1 {
            Some(SlackHostRetireRefusal::OutstandingDelivery)
        } else if self.pong_at.is_some() {
            Some(SlackHostRetireRefusal::PendingPong)
        } else {
            None
        };
        if let Some(reason) = reason {
            return SlackHostRetirement::Refused {
                socket: Box::new(self),
                reason,
            };
        }
        self.usable = false;
        let closed = timeout(RETIRE_BUDGET, async {
            if self.wire.send(Frame::Close(None)).await.is_err() {
                return false;
            }
            match self.wire.next().await {
                Some(Ok(Frame::Close(None))) => true,
                Some(Ok(Frame::Close(Some(frame)))) => frame.code == CloseCode::Normal,
                _ => false,
            }
        })
        .await;
        // The local transport cannot remain active behind an apparently
        // successful receipt, or be reused after an uncertain close.
        drop(self);
        match closed {
            Ok(true) => SlackHostRetirement::Retired(SlackHostRetired { _private: () }),
            _ => SlackHostRetirement::Unconfirmed,
        }
    }

    /// Never use incoming `response_url`. The optional private reply is sent
    /// only for a verified slash envelope that accepts a response in its ACK.
    /// A timed-out, failed or cancelled send makes this connection unusable.
    #[allow(
        clippy::boxed_local,
        reason = "consume the owned, non-replayable delivery handle"
    )]
    pub async fn acknowledge(
        &mut self,
        delivery: Box<SlackHostDelivery>,
        private_reply: Option<String>,
    ) -> Result<SlackHostAcknowledged, Error> {
        if !self.usable || !Arc::ptr_eq(&self.connection, &delivery.connection) {
            return Err(Error::Protocol(
                "Slack acknowledgement does not belong to this socket",
            ));
        }
        let mut ack = json!({"envelope_id":delivery.envelope_id});
        if let Some(text) = private_reply.filter(|_| delivery.slash.is_some()) {
            ack["payload"] = json!({"response_type":"ephemeral","text":text});
        }
        self.usable = false;
        timeout(
            ACK_BUDGET,
            self.wire.send(Frame::Text(ack.to_string().into())),
        )
        .await
        .map_err(|_| Error::Protocol("Slack socket acknowledgement timed out"))?
        .map_err(|_| Error::Protocol("Slack socket acknowledgement failed"))?;
        self.usable = true;
        Ok(SlackHostAcknowledged {
            files: delivery.files,
            thread_link: delivery
                .thread_command
                .and_then(|command| command.link)
                .map(|link| (link, self.identity.clone())),
        })
    }
}

fn parse_slash(identity: &SlackIdentity, envelope: &Value) -> Option<SlackHostSlash> {
    let body = &envelope["payload"];
    let app = identity.app_id()?;
    if envelope["type"] != "slash_commands"
        || envelope["accepts_response_payload"] != true
        || field(body, "team_id")? != identity.workspace_id()
        || body.get("api_app_id").is_some_and(|val| val != app)
        || body
            .get("is_enterprise_install")
            .is_some_and(|value| value != false && value != "false")
        || body.get("thread_ts").is_some()
        || body.get("thread_id").is_some()
    {
        return None;
    }
    let user = field(body, "user_id")?;
    if user == identity.bot_user_id() {
        return None;
    }
    let trigger = field(body, "trigger_id")
        .filter(|id| id.len() <= 256 && id.bytes().all(|b| b.is_ascii_graphic()))?;
    Some(SlackHostSlash {
        channel: field(body, "channel_id")?.into(),
        user: user.into(),
        command: field(body, "command")?.into(),
        text: body["text"].as_str()?.into(),
        trigger: trigger.into(),
    })
}

pub fn slack_host_id(id: &str) -> bool {
    (2..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// Unauthenticated mapping for host-side validation of a supplied event. This
/// does not create a trusted delivery or yield credential-bearing file URLs.
pub fn decode_host_message(
    workspace: &str,
    bot: &str,
    envelope: &Value,
) -> Option<SlackHostMessage> {
    let payload = &envelope["payload"];
    if envelope["type"] != "events_api" || payload["type"] != "event_callback" {
        return None;
    }
    let body = &payload["event"];
    if !matches!(body["type"].as_str()?, "message" | "app_mention")
        || !(body["subtype"].is_null() || body["subtype"] == "file_share")
        || !body["bot_id"].is_null()
        || !body["bot_profile"].is_null()
        || body["hidden"] == true
    {
        return None;
    }
    let team = field(payload, "team_id")?;
    if !workspace.is_empty() && team != workspace {
        return None;
    }
    let user = field(body, "user")?;
    if user == bot {
        return None;
    }
    let channel = field(body, "channel")?;
    let ts = field(body, "ts").filter(|ts| slack_host_timestamp(ts))?;
    let root = match body.get("thread_ts") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_str().filter(|ts| slack_host_timestamp(ts))?),
    };
    let raw = body["text"].as_str().unwrap_or_default();
    let mention = format!("<@{bot}>");
    let tag = (!bot.is_empty())
        .then(|| raw.split_once(&mention))
        .flatten();
    let text = if let Some((before, after)) = tag {
        let after = if before.ends_with(' ') {
            after.strip_prefix(' ').unwrap_or(after)
        } else {
            after
        };
        format!("{before}{after}")
    } else {
        raw.to_owned()
    };
    let text = text
        .trim()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    Some(SlackHostMessage {
        team_id: team.into(),
        user: user.into(),
        channel: channel.into(),
        channel_type: body["channel_type"].as_str().map(str::to_owned),
        ts: ts.into(),
        thread_ts: root.map(str::to_owned),
        text,
        mentioned: tag.is_some() || body["type"] == "app_mention",
        explicit_mention: tag.is_some(),
    })
}
