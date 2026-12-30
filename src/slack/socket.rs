//! Slack Socket Mode ingress. No raw-payload public admission entry point.
use super::{Slack, SlackSlashCommand};
#[path = "host_socket.rs"]
mod host;
#[path = "socket_interactions.rs"]
mod interactions;
use crate::websocket::{self, Frame, Socket, WebSocketConfig};
use crate::{Error, Message, access::AccessPolicy, check_text, commands::CommandCatalog, http};
use futures_util::{SinkExt, StreamExt};
pub use host::{
    SlackHostAcknowledged, SlackHostChoice, SlackHostDelivery, SlackHostFrame, SlackHostMessage,
    SlackHostRetireRefusal, SlackHostRetired, SlackHostRetirement, SlackHostSlash, SlackHostSocket,
    SlackThreadCommand, decode_host_message, slack_host_id, slack_host_menu_block_id,
};
pub use interactions::{SlackSocketChoice, SlackSocketReaction};
use reqwest::{Url, header};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use tokio::time::{Instant, timeout, timeout_at};

const MAX_FRAME: usize = 256 * 1024;
const ACK_BUDGET: Duration = Duration::from_millis(2500);
const OPEN_BUDGET: Duration = Duration::from_secs(10);
type Wire = Socket;

/// A connection authenticated by Slack's app-level token and bound to one
/// configured app and workspace. Never expose its temporary URL or raw frames.
pub struct SlackSocketMode<'a> {
    slack: &'a Slack,
    wire: Wire,
    usable: bool,
}

/// The host claims the replay key and selects a quick response before Slack's
/// three-second acknowledgement deadline. Defer actual work until returned.
#[non_exhaustive]
pub enum SlackSocketDecision {
    /// Empty ACK; do not return the event (e.g. replay).
    Ignore,
    /// Empty ACK; return the event for further processing.
    Accept,
    /// For commands only, ACK with plain text visible only to the invoking user. If Slack
    /// disallows payloads for the envelope, sends an empty ACK instead.
    AcceptWithPrivateReply(String),
}

#[non_exhaustive]
pub enum SlackSocketEvent<'a> {
    Message(Message),
    Command(SlackSlashCommand<'a>),
    Choice(SlackSocketChoice),
    ApprovalReaction(SlackSocketReaction),
}

impl Slack {
    /// Use an explicitly supplied app token with `connections:write` from
    /// the same Slack app. Discovers the URL from Slack on each connection,
    /// then verifies the Slack hello before returning any events.
    pub async fn connect_socket_mode(&self, app_token: &str) -> Result<SlackSocketMode<'_>, Error> {
        let response = self.open_socket_url(app_token).await?;
        if !is_slack_socket(&response) {
            return Err(Error::WrongDestination);
        }
        self.open_socket(response.as_str()).await
    }

    async fn open_socket_url(&self, app_token: &str) -> Result<Url, Error> {
        if !app_token.starts_with("xapp-")
            || app_token.len() <= 5
            || app_token.len() > 512
            || !app_token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(Error::Configuration);
        }
        let mut auth = header::HeaderValue::from_str(&format!("Bearer {app_token}"))
            .map_err(|_| Error::Configuration)?;
        auth.set_sensitive(true);
        let value = http::json(
            self.client
                .post(format!("{}/api/apps.connections.open", self.origin))
                .header(header::AUTHORIZATION, auth)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .timeout(OPEN_BUDGET),
        )
        .await?;
        Url::parse(
            value["url"]
                .as_str()
                .filter(|url| url.len() < 4096)
                .ok_or(Error::Payload)?,
        )
        .map_err(|_| Error::Payload)
    }

    async fn open_socket(&self, url: &str) -> Result<SlackSocketMode<'_>, Error> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_FRAME))
            .max_frame_size(Some(MAX_FRAME));
        timeout(OPEN_BUDGET, async {
            let mut wire = websocket::connect(url, Some(config))
                .await
                .map_err(|_| Error::Transport)?;
            let (hello, _) = receive(&mut wire).await?;
            if hello["type"] != "hello" || hello["connection_info"]["app_id"] != self.app {
                return Err(Error::Authentication);
            }
            Ok(SlackSocketMode {
                slack: self,
                wire,
                usable: true,
            })
        })
        .await
        .map_err(|_| Error::Transport)?
    }
}

fn is_slack_socket(url: &Url) -> bool {
    url.scheme() == "wss"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.path() == "/link/"
        && url.host_str().is_some_and(|host| {
            host == "wss.slack.com"
                || host
                    .strip_prefix("wss-")
                    .and_then(|part| part.strip_suffix(".slack.com"))
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()))
        })
}

impl SlackSocketMode<'_> {
    /// Receive ordinary text, a slash command, or a pending interaction candidate. For
    /// commands, `decide` must do only the immediate replay claim/response
    /// choice and return promptly; no agent turn should run inside it.
    ///
    /// Replies are one-shot and never retried by this client. An uncertain
    /// ACK invalidates the socket and returns no command. A successful local
    /// websocket send is not confirmation that Slack rendered the reply.
    /// A refresh/close returns a transport error; reconnect with a fresh URL.
    /// Choices and reaction candidates return only after an empty ACK; the host
    /// then resolves them against current policy and its pending state.
    /// Unsupported Slack events are ACKed and ignored.
    /// Use [`Self::next_with_admission`] instead when work must survive a crash.
    pub async fn next<'a>(
        &mut self,
        catalog: &CommandCatalog<'a>,
        policy: &AccessPolicy<'_>,
        mut decide: impl FnMut(&SlackSlashCommand<'a>) -> SlackSocketDecision,
    ) -> Result<SlackSocketEvent<'a>, Error> {
        self.next_with_admission(catalog, policy, |event| {
            std::future::ready(Ok(match event {
                SlackSocketEvent::Command(command) => decide(command),
                _ => SlackSocketDecision::Accept,
            }))
        })
        .await
    }

    /// Admit each supported event before sending its ACK. Extract owned fields
    /// in `admit` and return a future that commits the authorized job and its
    /// deduplication key together. Return `Ignore` for denied or duplicate work.
    /// Choices and reactions still require authorization against the pending prompt.
    /// Only a slash command can include a private reply in its ACK.
    ///
    /// Admission and ACK share a 2.5 second budget. Do not block the executor.
    /// On admission failure, timeout or cancellation, discard this connection.
    /// A host commit may survive a lost ACK: reconcile by event or replay key,
    /// not envelope ID. Slack redelivery is not guaranteed.
    pub async fn next_with_admission<'a, F>(
        &mut self,
        catalog: &CommandCatalog<'a>,
        policy: &AccessPolicy<'_>,
        mut admit: impl FnMut(&SlackSocketEvent<'a>) -> F,
    ) -> Result<SlackSocketEvent<'a>, Error>
    where
        F: Future<Output = Result<SlackSocketDecision, Error>>,
    {
        if !self.usable {
            return Err(Error::Transport);
        }
        loop {
            let (envelope, received) = match receive(&mut self.wire).await {
                Ok(frame) => frame,
                Err(error) => {
                    self.usable = false;
                    return Err(error);
                }
            };
            let kind = envelope["type"].as_str().unwrap_or_default();
            if kind == "disconnect" {
                self.usable = false;
                return Err(Error::Transport);
            }
            let Some(envelope_id) = envelope["envelope_id"].as_str().filter(|value| {
                !value.is_empty()
                    && value.len() <= 128
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }) else {
                self.usable = false;
                return Err(Error::Payload);
            };
            let body = &envelope["payload"];
            let mut reply = json!({"envelope_id":envelope_id});
            let mut admitted = match kind {
                "slash_commands" => self
                    .slack
                    .admit_socket_slash(body, catalog, policy)
                    .ok()
                    .map(SlackSocketEvent::Command),
                "interactive" => {
                    SlackSocketChoice::parse(self.slack, body).map(SlackSocketEvent::Choice)
                }
                "events_api" if body["event"]["type"] == "reaction_added" => {
                    SlackSocketReaction::parse(self.slack, body)
                        .map(SlackSocketEvent::ApprovalReaction)
                }
                "events_api" if body["type"] == "event_callback" => {
                    match self.slack.message(body) {
                        Ok(super::Ingress::Message(message)) => {
                            Some(SlackSocketEvent::Message(message))
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            // Cancellation during admission or send must retire the socket.
            // Do not re-send a possibly transmitted ACK on a fresh connection.
            self.usable = false;
            let deadline = received + ACK_BUDGET;
            if let Some(event) = &admitted {
                match timeout_at(deadline, admit(event))
                    .await
                    .map_err(|_| Error::Transport)??
                {
                    SlackSocketDecision::Ignore => admitted = None,
                    SlackSocketDecision::Accept => {}
                    SlackSocketDecision::AcceptWithPrivateReply(text) => {
                        if matches!(event, SlackSocketEvent::Command(_))
                            && envelope["accepts_response_payload"] == true
                            && check_text(&text, 3000).is_ok()
                        {
                            reply["payload"] =
                                json!({"response_type":"ephemeral","text":text,"mrkdwn":false});
                        }
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(Error::Transport);
            }
            timeout_at(
                deadline,
                self.wire.send(Frame::Text(reply.to_string().into())),
            )
            .await
            .map_err(|_| Error::Transport)?
            .map_err(|_| Error::Transport)?;
            self.usable = true;
            if let Some(event) = admitted {
                return Ok(event);
            }
        }
    }
}

impl Slack {
    fn admit_socket_slash<'a>(
        &self,
        body: &Value,
        catalog: &CommandCatalog<'a>,
        policy: &AccessPolicy<'_>,
    ) -> Result<SlackSlashCommand<'a>, Error> {
        let body = body.as_object().ok_or(Error::Payload)?;
        if body.contains_key("thread_ts")
            || body.contains_key("thread_id")
            || body
                .get("is_enterprise_install")
                .is_some_and(|flag| flag != false && flag != "false")
            || body
                .get("api_app_id")
                .is_some_and(|value| value != &self.app)
        {
            return Err(Error::WrongDestination);
        }
        let mut fields = BTreeMap::new();
        for field in [
            "team_id",
            "channel_id",
            "user_id",
            "command",
            "text",
            "trigger_id",
        ] {
            let value = body
                .get(field)
                .and_then(Value::as_str)
                .ok_or(Error::Payload)?;
            fields.insert(field.into(), value.into());
        }
        // The documented Socket Mode slash body need not carry api_app_id.
        // open_socket already verified the app in Slack's authenticated hello.
        fields.insert("api_app_id".into(), self.app.clone());
        self.admit_slash(catalog, policy, fields)
    }
}

async fn receive(wire: &mut Wire) -> Result<(Value, Instant), Error> {
    while let Some(frame) = wire.next().await {
        match frame.map_err(|_| Error::Transport)? {
            Frame::Text(text) => {
                let received = Instant::now();
                return serde_json::from_str(&text)
                    .map(|message| (message, received))
                    .map_err(|_| Error::Payload);
            }
            Frame::Ping(_) => {
                // Tungstenite queues the corresponding Pong on read.
                timeout(ACK_BUDGET, wire.flush())
                    .await
                    .map_err(|_| Error::Transport)?
                    .map_err(|_| Error::Transport)?;
            }
            Frame::Pong(_) => {}
            Frame::Close(_) => return Err(Error::Transport),
            _ => return Err(Error::Payload),
        }
    }
    Err(Error::Transport)
}

#[cfg(test)]
#[path = "../../tests/unit/slack/socket.rs"]
mod tests;
