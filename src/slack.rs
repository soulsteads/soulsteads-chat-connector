//! Slack Events API verification and Web API replies.
use crate::{
    Attachment, AttachmentChat, AttachmentFuture, AttachmentInfo, Destination, Error,
    MAX_ATTACHMENT_BYTES, Message, Provider, Receipt, Reply, check_text, http,
};
use hmac::{Hmac, Mac};
use reqwest::Client;
use serde_json::{Value, json};
use sha2::Sha256;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod approvals;
mod deferred;
#[cfg(feature = "slack-socket-mode")]
mod host_api;
mod menus;
mod slash;
#[cfg(feature = "slack-socket-mode")]
mod socket;
pub use approvals::{ApprovalDecision, ApprovalPrompt, ApprovalReaction};
#[cfg(feature = "slack-socket-mode")]
pub use host_api::{
    SlackActivity, SlackActivityMessage, SlackButtonMenu, SlackHostError, SlackIdentity,
    SlackRenderedMessage, SlackRichTextBlock, SlackRichTextSection, SlackRichTextSpan,
    SlackSelectMenu, SlackTextFiles, SlackToolPage, SlackToolRow, SlackWebApi, activity_text,
    escape_slack_text, render_activity, slack_host_timestamp, split_host_reply,
};
pub use menus::{MenuChoice, MenuStyle, PostedMenu};
pub use slash::{SlackSlashCommand, slack_slash_manifest_fragment};
#[cfg(feature = "slack-socket-mode")]
pub use socket::{
    SlackHostAcknowledged, SlackHostChoice, SlackHostDelivery, SlackHostFrame, SlackHostMessage,
    SlackHostRetireRefusal, SlackHostRetired, SlackHostRetirement, SlackHostSlash, SlackHostSocket,
    SlackSocketChoice, SlackSocketDecision, SlackSocketEvent, SlackSocketMode, SlackSocketReaction,
    SlackThreadCommand, decode_host_message, slack_host_id, slack_host_menu_block_id,
};

pub struct Slack {
    client: Client,
    origin: String,
    token: String,
    signing_secret: String,
    workspace: String,
    app: String,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum Ingress {
    /// Respond with HTTP 200 and this value as the plain response body.
    Challenge(String),
    /// A text message. Acknowledge promptly, process independently, and use
    /// the event ID to deduplicate retries.
    Message(Message),
    /// An authentic but unsupported event; acknowledge without processing.
    Ignored,
}

impl Slack {
    /// Set up one app installation. Does not send a request.
    pub fn new(
        token: impl Into<String>,
        signing_secret: impl Into<String>,
        workspace_id: impl Into<String>,
        app_id: impl Into<String>,
    ) -> Result<Self, Error> {
        let token = token.into();
        let signing_secret = signing_secret.into();
        let workspace = workspace_id.into();
        let app = app_id.into();
        if !token.starts_with("xoxb-")
            || token.len() <= 5
            || !token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || signing_secret.trim().is_empty()
            || !id(&workspace)
            || !id(&app)
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            client: http::client(Duration::from_secs(20))?,
            origin: "https://slack.com".into(),
            token,
            signing_secret,
            workspace,
            app,
        })
    }

    /// Verify the original, undecoded HTTP body and Slack headers before
    /// parsing. This rejects timestamps more than five minutes away. Your app
    /// is still responsible for replay deduplication within that window.
    pub fn event(&self, timestamp: &str, signature: &str, body: &[u8]) -> Result<Ingress, Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Authentication)?
            .as_secs();
        self.event_at(timestamp, signature, body, now)
    }

    fn event_at(
        &self,
        timestamp: &str,
        signature: &str,
        body: &[u8],
        now: u64,
    ) -> Result<Ingress, Error> {
        self.verify_signature(timestamp, signature, body, now)?;
        let payload: Value = serde_json::from_slice(body).map_err(|_| Error::Payload)?;
        match payload["type"].as_str() {
            Some("url_verification") => {
                let challenge = payload["challenge"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(Error::Payload)?;
                Ok(Ingress::Challenge(challenge.into()))
            }
            Some("event_callback") => self.message(&payload),
            _ => Ok(Ingress::Ignored),
        }
    }

    fn verify_signature(
        &self,
        timestamp: &str,
        signature: &str,
        body: &[u8],
        now: u64,
    ) -> Result<(), Error> {
        if body.len() > 256 * 1024 {
            return Err(Error::Payload);
        }
        if timestamp.is_empty()
            || timestamp.len() > 20
            || !timestamp.bytes().all(|b| b.is_ascii_digit())
            || timestamp
                .parse::<u64>()
                .ok()
                .is_none_or(|time| time.abs_diff(now) > 300)
        {
            return Err(Error::Authentication);
        }
        let supplied = decode_signature(signature).ok_or(Error::Authentication)?;
        let mut mac = Hmac::<Sha256>::new_from_slice(self.signing_secret.as_bytes())
            .map_err(|_| Error::Configuration)?;
        mac.update(b"v0:");
        mac.update(timestamp.as_bytes());
        mac.update(b":");
        mac.update(body);
        mac.verify_slice(&supplied)
            .map_err(|_| Error::Authentication)?;
        Ok(())
    }

    fn message(&self, payload: &Value) -> Result<Ingress, Error> {
        if payload["team_id"] != self.workspace || payload["api_app_id"] != self.app {
            return Err(Error::WrongDestination);
        }
        let event = &payload["event"];
        if event["type"] != "message"
            || (!event["subtype"].is_null() && event["subtype"] != "file_share")
            || !event["bot_id"].is_null()
            || !event["app_id"].is_null()
        {
            return Ok(Ingress::Ignored);
        }
        let text = event["text"].as_str().unwrap_or_default();
        let attachment = event["files"]
            .as_array()
            .and_then(|files| files.iter().find_map(SlackAttachment::from_event));
        if text.trim().is_empty() && attachment.is_none() {
            return Ok(Ingress::Ignored);
        }
        let event_id = required_id(&payload["event_id"])?;
        let actor = required_id(&event["user"])?;
        let channel = required_id(&event["channel"])?;
        let own_timestamp = required_timestamp(&event["ts"])?;
        let root = match event.get("thread_ts") {
            Some(root) if !root.is_null() => required_timestamp(root)?,
            _ => own_timestamp,
        };
        Ok(Ingress::Message(Message {
            provider: Provider::Slack,
            event_id: event_id.into(),
            sender_id: actor.into(),
            conversation_id: channel.into(),
            thread_id: Some(root.into()),
            text: text.into(),
            destination: Box::new(Destination::Slack {
                team: self.workspace.clone(),
                app: self.app.clone(),
                channel: channel.into(),
                root: root.into(),
                thread_reply: root != own_timestamp,
                attachment,
            }),
        }))
    }
}

#[derive(Clone)]
pub(crate) struct SlackAttachment {
    name: String,
    size: usize,
    download: reqwest::Url,
}

impl std::fmt::Debug for SlackAttachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlackAttachment")
            .field("info", &self.info())
            .finish_non_exhaustive()
    }
}

impl SlackAttachment {
    pub(crate) fn info(&self) -> AttachmentInfo {
        AttachmentInfo {
            filename: self.name.clone(),
            size: self.size,
        }
    }

    fn from_event(file: &Value) -> Option<Self> {
        if file["is_external"] == true || file["mode"].as_str().is_some_and(|mode| mode != "hosted")
        {
            return None;
        }
        let name = file["name"]
            .as_str()
            .filter(|name| crate::attachment::valid_filename(name))?;
        let download = file["url_private_download"]
            .as_str()
            .or_else(|| file["url_private"].as_str())
            .and_then(|url| file_endpoint(url, "/files-pri/"))?;
        let size = file["size"]
            .as_u64()
            .map(|size| usize::try_from(size).unwrap_or(usize::MAX))
            .unwrap_or(0);
        Some(Self {
            name: name.into(),
            size,
            download,
        })
    }
}

fn file_endpoint(value: &str, path_prefix: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(value).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some("files.slack.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.path().starts_with(path_prefix))
    .then_some(url)
}

impl AttachmentChat for Slack {
    fn receive_attachment<'a>(
        &'a self,
        message: &'a Message,
    ) -> AttachmentFuture<'a, Option<Attachment>> {
        Box::pin(async move {
            self.reply_destination(message)?;
            let Destination::Slack {
                attachment: Some(file),
                ..
            } = message.destination.as_ref()
            else {
                return Ok(None);
            };
            if file.size > MAX_ATTACHMENT_BYTES {
                return Err(Error::AttachmentLimit);
            }
            let mut response = http::checked(
                self.client
                    .get(self.file_request_url(&file.download)?)
                    .bearer_auth(&self.token),
            )
            .await?;
            if response
                .content_length()
                .is_some_and(|size| size > MAX_ATTACHMENT_BYTES as u64)
            {
                return Err(Error::AttachmentLimit);
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
                if chunk.len() > MAX_ATTACHMENT_BYTES - bytes.len() {
                    return Err(Error::AttachmentLimit);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(Some(Attachment::new(file.name.clone(), bytes)?))
        })
    }

    fn reply_with_attachment<'a>(
        &'a self,
        to: &'a Message,
        text: &'a str,
        attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(self.send_file(to, text, attachment, false))
    }

    fn reply_with_attachment_in_context<'a>(
        &'a self,
        to: &'a Message,
        text: &'a str,
        attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(self.send_file(
            to,
            text,
            attachment,
            to.context() == crate::ChatContext::Main,
        ))
    }
}

impl Slack {
    async fn send_file(
        &self,
        to: &Message,
        text: &str,
        attachment: &Attachment,
        top_level: bool,
    ) -> Result<Receipt, Error> {
        let (channel, root) = self.reply_destination(to)?;
        let caption = text.trim();
        if !caption.is_empty() {
            check_text(caption, 3000)?;
        }
        let ticket = http::json(
            self.client
                .post(format!("{}/api/files.getUploadURLExternal", self.origin))
                .bearer_auth(&self.token)
                .form(&[
                    ("filename", attachment.filename().to_owned()),
                    ("length", attachment.bytes().len().to_string()),
                ]),
        )
        .await?;
        let file_id = required_id(&ticket["file_id"])?;
        let target = ticket["upload_url"]
            .as_str()
            .and_then(|url| file_endpoint(url, "/upload/v1/"))
            .ok_or(Error::Payload)?;
        // The upload URL already authorizes the raw bytes. Never send the bot
        // token to the file upload endpoint, or follow a redirect there.
        let response = http::checked(
            self.client
                .post(self.file_request_url(&target)?)
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .body(attachment.bytes().to_vec()),
        )
        .await?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(Error::Payload);
        }

        let mut completion = json!({
            "files": [{"id": file_id, "title": attachment.filename()}],
            "channel_id": channel,
        });
        if !top_level {
            completion["thread_ts"] = json!(root);
        }
        if !caption.is_empty() {
            // A plain-text Block Kit section avoids interpreting agent text
            // as mentions or formatting. The API takes blocks as a JSON string.
            completion["blocks"] = json!([{
                "type": "section",
                "text": {"type": "plain_text", "text": caption}
            }])
            .to_string()
            .into();
        }
        let result = http::json(
            self.client
                .post(format!("{}/api/files.completeUploadExternal", self.origin))
                .bearer_auth(&self.token)
                .json(&completion),
        )
        .await?;
        if result["files"].get(0).and_then(|file| file["id"].as_str()) != Some(file_id) {
            return Err(Error::Payload);
        }
        // Slack confirms a file ID rather than a message timestamp. This
        // receipt is an upload confirmation, not an editable chat reply.
        Ok(Receipt {
            message_id: file_id.into(),
        })
    }
}

fn id(text: &str) -> bool {
    !text.is_empty() && text.len() <= 64 && text.bytes().all(|c| c.is_ascii_alphanumeric())
}

fn required_id(value: &Value) -> Result<&str, Error> {
    value.as_str().filter(|s| id(s)).ok_or(Error::Payload)
}

fn valid_timestamp(s: &str) -> bool {
    s.len() <= 32
        && s.split_once('.').is_some_and(|(a, b)| {
            !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
        })
}

fn required_timestamp(value: &Value) -> Result<&str, Error> {
    value
        .as_str()
        .filter(|s| valid_timestamp(s))
        .ok_or(Error::Payload)
}

fn decode_signature(signature: &str) -> Option<[u8; 32]> {
    decode_tag(signature.strip_prefix("v0=")?)
}

fn decode_tag(tag: &str) -> Option<[u8; 32]> {
    let hex = tag.as_bytes();
    if hex.len() != 64 {
        return None;
    }
    let mut result = [0; 32];
    fn nibble(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    for (i, pair) in hex.as_chunks::<2>().0.iter().enumerate() {
        result[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(result)
}

impl crate::Typing for Slack {
    async fn typing(&self, to: &Message) -> Result<crate::TypingOutcome, Error> {
        match to.destination.as_ref() {
            Destination::Slack { team, app, .. } if team == &self.workspace && app == &self.app => {
                // Events API/Web API connector, not a legacy RTM session.
                Ok(crate::TypingOutcome::Unsupported)
            }
            _ => Err(Error::WrongDestination),
        }
    }
}

impl Reply for Slack {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        self.send_reply(to, text, false, false).await
    }

    #[cfg(feature = "formatting")]
    async fn reply_formatted(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        if text.provider() != Provider::Slack {
            return Err(Error::WrongDestination);
        }
        self.send_reply(to, text.body(), true, false).await
    }

    async fn reply_formatted_in_context(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        if text.provider() != Provider::Slack {
            return Err(Error::WrongDestination);
        }
        self.send_reply(
            to,
            text.body(),
            true,
            to.context() == crate::ChatContext::Main,
        )
        .await
    }

    #[cfg(feature = "formatting")]
    fn supports_edits(&self) -> bool {
        true
    }

    #[cfg(feature = "formatting")]
    async fn edit_formatted(
        &self,
        to: &Message,
        posted: &crate::PostedReply,
        text: &crate::format::FormattedText,
    ) -> Result<(), Error> {
        posted.validate(to)?;
        let (channel, _) = self.reply_destination(to)?;
        if text.provider() != Provider::Slack {
            return Err(Error::WrongDestination);
        }
        let ts = posted.message_id();
        if !valid_timestamp(ts) {
            return Err(Error::Payload);
        }
        check_text(text.body(), 4000)?;
        // Updating the existing timestamp retains its thread; don't supply
        // thread_ts, reset mention parsing, or promote it to the channel.
        let body = json!({
            "channel": channel, "ts": ts, "text": text.body(),
            "parse": "none", "link_names": false, "reply_broadcast": false
        });
        let value = http::json(
            self.client
                .post(format!("{}/api/chat.update", self.origin))
                .bearer_auth(&self.token)
                .json(&body),
        )
        .await?;
        if value["channel"].as_str() != Some(channel) || value["ts"].as_str() != Some(ts) {
            return Err(Error::Payload);
        }
        Ok(())
    }
}

impl Slack {
    fn reply_destination<'a>(&self, to: &'a Message) -> Result<(&'a str, &'a str), Error> {
        match to.destination.as_ref() {
            Destination::Slack {
                team,
                app,
                channel,
                root,
                ..
            } if team == &self.workspace && app == &self.app => Ok((channel, root)),
            _ => Err(Error::WrongDestination),
        }
    }

    fn file_request_url(&self, target: &reqwest::Url) -> Result<reqwest::Url, Error> {
        #[cfg(test)]
        if self.origin.starts_with("http://127.0.0.1:") {
            let mut url = reqwest::Url::parse(&self.origin).map_err(|_| Error::Configuration)?;
            url.set_path(target.path());
            url.set_query(target.query());
            return Ok(url);
        }
        Ok(target.clone())
    }

    async fn send_reply(
        &self,
        to: &Message,
        text: &str,
        mrkdwn: bool,
        top_level: bool,
    ) -> Result<Receipt, Error> {
        let (channel, root) = self.reply_destination(to)?;
        self.post_reply(channel, (!top_level).then_some(root), text, mrkdwn)
            .await
    }

    async fn post_reply(
        &self,
        channel: &str,
        thread: Option<&str>,
        text: &str,
        mrkdwn: bool,
    ) -> Result<Receipt, Error> {
        check_text(text, 4000)?;
        // Encode Slack's control characters so reply text cannot become
        // a structured mention or a labeled link.
        let escaped;
        let text = if mrkdwn {
            text
        } else {
            escaped = text
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            &escaped
        };
        let mut body = json!({"channel":channel,"text":text,
            "mrkdwn":mrkdwn,"parse":"none","link_names":false,"unfurl_links":false,"unfurl_media":false});
        if let Some(root) = thread {
            body["thread_ts"] = json!(root);
        }
        let value = http::json(
            self.client
                .post(format!("{}/api/chat.postMessage", self.origin))
                .bearer_auth(&self.token)
                .json(&body),
        )
        .await?;
        Ok(Receipt {
            message_id: required_timestamp(&value["ts"])?.into(),
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/slack.rs"]
mod tests;
