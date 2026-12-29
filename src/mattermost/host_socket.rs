//! Wire adapter for hosts that already verify their bot through REST and
//! select how to admit raw authenticated-server events.

use super::{FRAME_LIMIT, Frame, Socket, WebSocketConfig, websocket};
use futures_util::{SinkExt, StreamExt};
use reqwest::Url;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, Interval, interval_at};

use super::{HostSocketEvent, host_attachments::HostPostedFiles};

#[cfg(test)]
#[path = "host_wire_tests.rs"]
mod tests;

/// Wire facts for a Mattermost `posted` event, with no host admission or
/// destination policy applied. Both native encoded posts and decoded objects
/// use the same envelope and broadcast-channel checks as `decode_post`.
#[derive(Debug, PartialEq, Eq)]
pub struct HostPosted {
    pub post_id: Option<String>,
    pub channel_id: Option<String>,
    pub user_id: Option<String>,
    /// `Some("")` is a top-level post, not a reply to its own ID.
    pub root_id: Option<String>,
    pub post_type: Option<String>,
    pub channel_type: Option<String>,
    pub message: String,
    pub files: HostPostedFiles,
}

impl HostPosted {
    pub fn decode(packet: &Value) -> Option<Self> {
        let post = super::decode_post(packet)?;
        let field = |name: &str| post[name].as_str().map(str::to_owned);
        Some(Self {
            post_id: field("id"),
            channel_id: field("channel_id"),
            user_id: field("user_id"),
            root_id: field("root_id"),
            post_type: field("type"),
            channel_type: packet["data"]["channel_type"].as_str().map(str::to_owned),
            message: field("message").unwrap_or_default(),
            files: HostPostedFiles::from_post(&post),
        })
    }
}

pub struct HostSocket {
    socket: Socket,
    typing_seq: u64,
    keepalive: Interval,
}

impl HostSocket {
    /// Upgrade the host's configured site URL and send one Mattermost
    /// authentication challenge. Read the resulting events with `next_event`.
    pub async fn connect(site: &str, token: &str) -> Result<Self, super::HostSocketError> {
        use super::HostSocketError as Error;
        let mut url = Url::parse(site).map_err(|_| Error::Address)?;
        let scheme = match url.scheme() {
            "https" => "wss",
            "http" => "ws",
            _ => return Err(Error::Address),
        };
        if !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::Address);
        }
        url.set_scheme(scheme).map_err(|_| Error::Address)?;
        url.set_path(&format!(
            "{}/api/v4/websocket",
            url.path().trim_end_matches('/')
        ));
        let config = WebSocketConfig::default()
            .max_message_size(Some(FRAME_LIMIT))
            .max_frame_size(Some(FRAME_LIMIT));
        let mut socket = websocket::connect(url.as_str(), Some(config)).await?;
        socket
            .send(
                json!({"seq":1,"action":"authentication_challenge","data":{"token":token}})
                    .to_string()
                    .into(),
            )
            .await
            .map_err(|_| Error::Transport)?;
        let period = Duration::from_secs(30);
        Ok(Self {
            socket,
            typing_seq: 2,
            keepalive: interval_at(Instant::now() + period, period),
        })
    }

    /// Read the next wire event while sending the connection's periodic pings.
    /// The host decides whether a received authentication response or pong
    /// establishes health. Poll this method alongside the host's shutdown and
    /// other socket operations.
    pub async fn next_event(&mut self) -> Result<HostSocketEvent, super::HostSocketError> {
        use super::HostSocketError as Error;
        let frame = loop {
            tokio::select! {
                frame = self.socket.next() => break frame,
                _ = self.keepalive.tick() => self.ping().await?,
            }
        };
        Ok(match frame {
            Some(Ok(Frame::Text(text))) => {
                let value: Value = serde_json::from_str(&text).map_err(|_| Error::Payload)?;
                if value["seq_reply"] == 1 {
                    if value["status"] == "OK" {
                        HostSocketEvent::Authenticated
                    } else {
                        HostSocketEvent::AuthenticationRejected
                    }
                } else {
                    HostSocketEvent::Frame(value)
                }
            }
            Some(Ok(Frame::Pong(_))) => HostSocketEvent::Pong,
            Some(Ok(Frame::Close(_))) | None => HostSocketEvent::Closed,
            Some(Ok(_)) => HostSocketEvent::Ignored,
            Some(Err(_)) => return Err(Error::Transport),
        })
    }

    pub async fn typing(&mut self, room: &str, root: &str) -> Result<(), super::HostSocketError> {
        use super::HostSocketError as Error;
        let frame = json!({"action":"user_typing","seq":self.typing_seq,"data":{"channel_id":room,"parent_id":root}});
        self.typing_seq = self.typing_seq.checked_add(1).ok_or(Error::Transport)?;
        tokio::time::timeout(
            Duration::from_secs(2),
            self.socket.send(frame.to_string().into()),
        )
        .await
        .map_err(|_| Error::Transport)?
        .map_err(|_| Error::Transport)
    }

    pub async fn ping(&mut self) -> Result<(), super::HostSocketError> {
        self.socket
            .send(Frame::Ping(Vec::new().into()))
            .await
            .map_err(|_| super::HostSocketError::Transport)
    }

    pub async fn close(&mut self) {
        let _ = self.socket.close(None).await;
    }
}
