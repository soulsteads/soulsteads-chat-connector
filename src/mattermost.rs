//! Mattermost bot transport for authenticated WebSocket posts and REST replies.
mod attachments;
mod choices;
mod host_attachments;
mod host_callbacks;
pub use host_callbacks::{
    HOST_CALLBACK_MAX_BYTES, HostConversation, HostPick, HostPickContext, HostPicker,
    HostPickerOption, HostSlashForm, host_action_text, host_slash_text,
};
mod host_posts;
mod host_socket;
pub use host_attachments::{HostAttachment, HostAttachmentError, HostAttachments, HostPostedFiles};
pub use host_posts::{HostConfirmedPosts, HostPostError, HostPostIntent, HostPosts};

/// Stable endpoint key for a host-owned delivery receipt. No request is sent.
pub fn host_post_origin(site: &str) -> Option<Url> {
    let api = crate::bot_http::BotHttp::new(crate::bot_http::Platform::Mattermost, site, "");
    let url = api.url("posts").ok()?;
    (url.query().is_none() && url.fragment().is_none()).then_some(url)
}
pub use host_socket::{HostPosted, HostSocket};
mod reactions;
mod slash;
use crate::websocket::{self, Frame, Socket, WebSocketConfig};
use crate::{Destination, Error, Message, Provider, Receipt, Reply, check_text, http};
pub(crate) use attachments::MattermostAttachment;
pub use choices::{
    MattermostChoice, MattermostChoiceMenu, MattermostChoiceRoute, MattermostChoiceSelection,
    MattermostPendingChoice,
};
use futures_util::{SinkExt, StreamExt};
pub use reactions::{
    MattermostApprovalDecision, MattermostApprovalEvent, MattermostApprovalGateway,
    MattermostApprovalReaction, MattermostPendingReactionApproval,
};
use reqwest::{Url, header::HeaderValue};
use serde_json::{Value, json};
pub use slash::{MattermostSlashCommand, MattermostSlashInvocation};
use std::time::Duration;
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const IO_TIMEOUT: Duration = Duration::from_secs(15);
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const FRAME_LIMIT: usize = 2 * 1024 * 1024;
const QUEUE_CAPACITY: usize = 64;
const REPLY_LIMIT: usize = 4000;

pub enum HostSocketEvent {
    Authenticated,
    AuthenticationRejected,
    Frame(Value),
    Pong,
    Closed,
    Ignored,
}

#[derive(Debug, thiserror::Error)]
pub enum HostSocketError {
    #[error("Invalid Mattermost WebSocket URL")]
    Address,
    #[error(transparent)]
    Connect(#[from] websocket::ConnectError),
    #[error("Mattermost WebSocket transport failed")]
    Transport,
    #[error("Invalid Mattermost WebSocket payload")]
    Payload,
}

pub struct Mattermost {
    api: Url,
    auth: HeaderValue,
    bot_id: String,
    client: reqwest::Client,
}

impl Mattermost {
    /// Configure a trusted Mattermost site URL, bot token, and bot user ID.
    /// Supports sites installed under a URL subpath, for example
    /// `https://chat.example.org/mattermost`. Tokens are never redirected to
    /// another host, and plain HTTP is not supported.
    pub fn new(base_url: &str, token: &str, bot_id: impl Into<String>) -> Result<Self, Error> {
        let bot_id = bot_id.into();
        let mut api = Url::parse(base_url).map_err(|_| Error::Configuration)?;
        let accepted_scheme = api.scheme() == "https"
            || (cfg!(test) && api.scheme() == "http" && api.host_str() == Some("127.0.0.1"));
        if !accepted_scheme
            || !api.has_host()
            || !api.username().is_empty()
            || api.password().is_some()
            || api.query().is_some()
            || api.fragment().is_some()
            || token.is_empty()
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            || !valid_id(&bot_id)
        {
            return Err(Error::Configuration);
        }
        api.path_segments_mut()
            .map_err(|_| Error::Configuration)?
            .pop_if_empty()
            .extend(["api", "v4"]);
        let mut auth =
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| Error::Configuration)?;
        auth.set_sensitive(true);
        Ok(Self {
            api,
            auth,
            bot_id,
            client: http::client(IO_TIMEOUT)?,
        })
    }

    fn endpoint(&self, segments: &[&str]) -> Url {
        let mut endpoint = self.api.clone();
        endpoint
            .path_segments_mut()
            .expect("Mattermost API URL always has hierarchical path segments")
            .extend(segments.iter().copied());
        endpoint
    }

    /// Open a WebSocket using the bot token in the upgrade request. Confirms
    /// that the token is for the configured bot, then checks the authenticated
    /// hello before ingesting posts. Reconnection/backfill is caller-owned.
    pub async fn connect(&self) -> Result<Gateway, Error> {
        self.connect_inner(false).await
    }

    async fn connect_inner(&self, approvals: bool) -> Result<Gateway, Error> {
        let bot = http::body_json(
            self.client
                .get(self.endpoint(&["users", "me"]))
                .header(reqwest::header::AUTHORIZATION, self.auth.clone()),
        )
        .await?;
        if bot["id"].as_str() != Some(self.bot_id.as_str()) || bot["is_bot"] != true {
            return Err(Error::Authentication);
        }

        let mut ws_url = self.endpoint(&["websocket"]);
        let ws_scheme = if ws_url.scheme() == "https" {
            "wss"
        } else {
            "ws"
        };
        ws_url
            .set_scheme(ws_scheme)
            .map_err(|_| Error::Configuration)?;
        let mut request = ws_url
            .as_str()
            .into_client_request()
            .map_err(|_| Error::Configuration)?;
        request
            .headers_mut()
            .insert(reqwest::header::AUTHORIZATION, self.auth.clone());
        let config = WebSocketConfig::default()
            .max_message_size(Some(FRAME_LIMIT))
            .max_frame_size(Some(FRAME_LIMIT));
        let mut socket =
            tokio::time::timeout(IO_TIMEOUT, websocket::connect(request, Some(config)))
                .await
                .map_err(|_| Error::GatewayTimeout)?
                .map_err(|_| Error::Transport)?;
        let hello = tokio::time::timeout(IO_TIMEOUT, receive(&mut socket))
            .await
            .map_err(|_| Error::GatewayTimeout)??;
        if hello["event"] != "hello"
            || hello["broadcast"]["user_id"].as_str() != Some(self.bot_id.as_str())
        {
            return Err(Error::Authentication);
        }
        let (events, inbox) = mpsc::channel(QUEUE_CAPACITY);
        let driver = tokio::spawn(drive(
            socket,
            self.api.as_str().into(),
            self.bot_id.clone(),
            events,
            approvals,
        ));
        Ok(Gateway {
            inbox,
            driver: Some(driver),
        })
    }
}

/// Ordered events from one authenticated Mattermost WebSocket connection.
pub struct Gateway {
    inbox: mpsc::Receiver<MattermostApprovalEvent>,
    driver: Option<JoinHandle<Result<(), Error>>>,
}

impl Gateway {
    /// Wait for an event. The socket keeps servicing ping frames independently
    /// of the caller. Drop the connection after a terminal error.
    pub async fn next_message(&mut self) -> Result<Message, Error> {
        match self.next_event().await? {
            MattermostApprovalEvent::Message(message) => Ok(message),
            MattermostApprovalEvent::Reaction(_) => Err(Error::Payload),
        }
    }

    async fn next_event(&mut self) -> Result<MattermostApprovalEvent, Error> {
        if let Some(event) = self.inbox.recv().await {
            return Ok(event);
        }
        if let Some(driver) = &mut self.driver {
            let result = driver.await;
            self.driver = None;
            result.map_err(|_| Error::GatewayClosed(None))??;
        }
        Err(Error::GatewayClosed(None))
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        if let Some(driver) = &self.driver {
            driver.abort();
        }
    }
}

impl crate::Typing for Mattermost {
    async fn typing(&self, to: &Message) -> Result<crate::TypingOutcome, Error> {
        let (channel, root) = match to.destination.as_ref() {
            Destination::Mattermost {
                origin,
                bot,
                channel,
                root,
                ..
            } if origin == self.api.as_str() && bot == &self.bot_id => (channel, root),
            _ => return Err(Error::WrongDestination),
        };
        let mut body = json!({"channel_id": channel});
        if !root.is_empty() {
            body["parent_id"] = json!(root);
        }
        http::checked(
            self.client
                .post(self.endpoint(&["users", &self.bot_id, "typing"]))
                .header(reqwest::header::AUTHORIZATION, self.auth.clone())
                .json(&body),
        )
        .await?;
        Ok(crate::TypingOutcome::Sent)
    }
}

impl Reply for Mattermost {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        check_text(text, REPLY_LIMIT)?;
        let text = text.replace('@', "@\u{200b}");
        self.send_reply(to, &text, false).await
    }

    #[cfg(feature = "formatting")]
    async fn reply_formatted(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        if text.provider() != Provider::Mattermost {
            return Err(Error::WrongDestination);
        }
        self.send_reply(to, text.body(), false).await
    }

    async fn reply_formatted_in_context(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        if text.provider() != Provider::Mattermost {
            return Err(Error::WrongDestination);
        }
        self.send_reply(to, text.body(), to.context() == crate::ChatContext::Main)
            .await
    }

    fn supports_edits(&self) -> bool {
        true
    }

    async fn edit_formatted(
        &self,
        to: &Message,
        posted: &crate::PostedReply,
        text: &crate::format::FormattedText,
    ) -> Result<(), Error> {
        posted.validate(to)?;
        let (channel, root) = match to.destination.as_ref() {
            Destination::Mattermost {
                origin,
                bot,
                channel,
                root,
                ..
            } if origin == self.api.as_str() && bot == &self.bot_id => (channel, root),
            _ => return Err(Error::WrongDestination),
        };
        if text.provider() != Provider::Mattermost {
            return Err(Error::WrongDestination);
        }
        check_text(text.body(), REPLY_LIMIT)?;
        let post = posted.message_id();
        if !valid_id(post) {
            return Err(Error::Payload);
        }
        let expected_root = match to.context() {
            crate::ChatContext::Main => "",
            crate::ChatContext::Thread(_) => root.as_str(),
            crate::ChatContext::Unknown => return Err(Error::WrongDestination),
        };
        // PatchPost updates only the text; it does not replace the reply's
        // root, props or attachments. The renderer already neutralizes tags.
        let result = http::body_json(
            self.client
                .put(self.endpoint(&["posts", post, "patch"]))
                .header(reqwest::header::AUTHORIZATION, self.auth.clone())
                .json(&json!({"message": text.body()})),
        )
        .await?;
        if id(&result["id"]) != Some(post)
            || id(&result["channel_id"]) != Some(channel)
            || result["root_id"].as_str() != Some(expected_root)
        {
            return Err(Error::Payload);
        }
        Ok(())
    }
}

impl Mattermost {
    async fn send_reply(
        &self,
        to: &Message,
        text: &str,
        top_level: bool,
    ) -> Result<Receipt, Error> {
        let (channel, root) = match to.destination.as_ref() {
            Destination::Mattermost {
                origin,
                bot,
                channel,
                root,
                ..
            } if origin == self.api.as_str() && bot == &self.bot_id => (channel, root),
            _ => return Err(Error::WrongDestination),
        };
        check_text(text, REPLY_LIMIT)?;
        let result = http::body_json(
            self.client
                .post(self.endpoint(&["posts"]))
                .query(&[("silent", "true")])
                .header(reqwest::header::AUTHORIZATION, self.auth.clone())
                .json(&json!({
                    "channel_id": channel,
                    "root_id": if top_level { "" } else { root },
                    "message": text
                })),
        )
        .await?;
        Ok(Receipt {
            message_id: id(&result["id"]).ok_or(Error::Payload)?.into(),
        })
    }
}

/// A canonical Mattermost ID suitable for wire destinations and callback scopes.
pub fn valid_id(value: &str) -> bool {
    value.len() == 26
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

fn id(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| valid_id(value))
}

fn flagged(value: &Value) -> bool {
    value == true || value == "true"
}

/// Decode the provider's `posted` envelope. A native frame embeds JSON in
/// `data.post`; an already-decoded frame can supply the same Post as an object.
/// A populated broadcast channel must agree with the post's own channel.
/// The returned object is wire data, not an authorization or a reply target.
pub fn decode_post(packet: &Value) -> Option<std::borrow::Cow<'_, Value>> {
    use std::borrow::Cow;
    if packet["event"] != "posted" {
        return None;
    }
    let wire = &packet["data"]["post"];
    let post = match wire {
        Value::String(encoded) => Cow::Owned(serde_json::from_str::<Value>(encoded).ok()?),
        Value::Object(_) => Cow::Borrowed(wire),
        _ => return None,
    };
    if !post.is_object()
        || packet["broadcast"]["channel_id"]
            .as_str()
            .is_some_and(|broadcast| {
                !broadcast.is_empty() && post["channel_id"].as_str() != Some(broadcast)
            })
    {
        return None;
    }
    Some(post)
}

fn posted(packet: &Value, origin: &str, bot: &str) -> Option<Message> {
    let post = decode_post(packet)?;
    if post["type"].as_str() != Some("")
        || post["delete_at"]
            .as_u64()
            .is_some_and(|deleted| deleted != 0)
        || flagged(&post["props"]["from_bot"])
        || flagged(&post["props"]["from_webhook"])
    {
        return None;
    }
    let event = id(&post["id"])?;
    let sender = id(&post["user_id"])?;
    let channel = id(&post["channel_id"])?;
    let root = match post["root_id"].as_str()? {
        "" => event,
        root if valid_id(root) => root,
        _ => return None,
    };
    let text = post["message"].as_str()?;
    let attachment = MattermostAttachment::parse(&post);
    if sender == bot || (attachment.is_none() && text.trim().is_empty()) {
        return None;
    }

    Some(Message {
        provider: Provider::Mattermost,
        event_id: event.into(),
        sender_id: sender.into(),
        conversation_id: channel.into(),
        thread_id: (root != event).then(|| root.into()),
        text: text.into(),
        destination: Box::new(Destination::Mattermost {
            origin: origin.into(),
            bot: bot.into(),
            channel: channel.into(),
            root: root.into(),
            attachment,
        }),
    })
}

async fn receive(socket: &mut Socket) -> Result<Value, Error> {
    loop {
        let frame = tokio::time::timeout(IDLE_TIMEOUT, socket.next())
            .await
            .map_err(|_| Error::GatewayTimeout)?;
        match frame {
            Some(Ok(Frame::Text(text))) => {
                return serde_json::from_str(&text).map_err(|_| Error::Payload);
            }
            Some(Ok(Frame::Ping(_))) => {
                // Tungstenite enqueues the pong when it receives the ping.
                tokio::time::timeout(IO_TIMEOUT, socket.flush())
                    .await
                    .map_err(|_| Error::GatewayTimeout)?
                    .map_err(|_| Error::Transport)?;
            }
            Some(Ok(Frame::Pong(_))) => {}
            Some(Ok(Frame::Close(close))) => {
                return Err(Error::GatewayClosed(close.map(|close| close.code.into())));
            }
            Some(Ok(_)) => return Err(Error::Payload),
            Some(Err(_)) | None => return Err(Error::GatewayClosed(None)),
        }
    }
}

async fn drive(
    mut socket: Socket,
    origin: String,
    bot: String,
    events: mpsc::Sender<MattermostApprovalEvent>,
    approvals: bool,
) -> Result<(), Error> {
    loop {
        tokio::select! {
            _ = events.closed() => return Ok(()),
            packet = receive(&mut socket) => {
                let packet = packet?;
                let event = posted(&packet, &origin, &bot).map(MattermostApprovalEvent::Message)
                    .or_else(|| approvals.then(|| reactions::parse(&packet,&origin,&bot)).flatten().map(MattermostApprovalEvent::Reaction));
                if let Some(event) = event {
                    events.try_send(event).map_err(|error| match error {
                        mpsc::error::TrySendError::Full(_) => Error::GatewayBackpressure,
                        mpsc::error::TrySendError::Closed(_) => Error::GatewayClosed(None),
                    })?;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/mattermost.rs"]
mod tests;

/// Split an ordinary host reply at Mattermost’s conservative UTF-16 limit.
pub fn split_host_reply(mut text: &str) -> Vec<String> {
    use crate::format::grapheme_boundary;
    const MATTERMOST_REPLY_LIMIT: usize = 3900;
    let mut chunks = Vec::new();
    while !text.is_empty() {
        let boundary = grapheme_boundary(text, MATTERMOST_REPLY_LIMIT);
        let (chunk, rest) = text.split_at(boundary);
        chunks.push(chunk.to_owned());
        text = rest;
    }
    chunks
}

#[cfg(test)]
mod host_reply_tests {
    use super::split_host_reply;

    #[test]
    fn mattermost_host_replies_preserve_whole_graphemes_across_the_utf16_limit() {
        let prefix = "a".repeat(3899);
        let input = format!("{prefix}👩🏾‍💻z");
        assert_eq!(split_host_reply(&input), [prefix, "👩🏾‍💻z".into()]);
        assert!(split_host_reply("").is_empty());
        let oversized_cluster = format!("e{}", "\u{301}".repeat(4000));
        let chunks = split_host_reply(&oversized_cluster);
        assert_eq!(chunks.concat(), oversized_cluster);
        assert_eq!(chunks[0].encode_utf16().count(), 3900);
    }
}
