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
mod menus;
pub use approvals::{ApprovalDecision, ApprovalPrompt, ApprovalReaction};
pub use menus::{MenuChoice, MenuStyle, PostedMenu};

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
    let hex = signature.strip_prefix("v0=")?.as_bytes();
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
        if !top_level {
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
mod tests {
    use super::*;
    use crate::test_support::server;
    const TIME: u64 = 1_531_420_618;

    fn signature(body: &[u8]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(b"test-signing-key").unwrap();
        mac.update(b"v0:1531420618:");
        mac.update(body);
        let tag = mac.finalize().into_bytes();
        let mut signature = "v0=".to_string();
        for b in tag {
            use std::fmt::Write;
            write!(signature, "{b:02x}").unwrap();
        }
        signature
    }

    fn fixture() -> Value {
        json!({"type":"event_callback","team_id":"T10","api_app_id":"A20","event_id":"Ev30",
            "event":{"type":"message","text":"ping","channel":"C40","user":"U50","ts":"168000.0002","thread_ts":"168000.0001"}})
    }

    fn event(bot: &Slack, payload: Value) -> Result<Ingress, Error> {
        let bytes = serde_json::to_vec(&payload).unwrap();
        bot.event_at("1531420618", &signature(&bytes), &bytes, TIME)
    }

    #[tokio::test]
    async fn slack_main_menu_does_not_start_or_accept_a_thread() {
        let (origin, calls) = server(vec![(
            200,
            "",
            json!({"ok":true,"ts":"168001.0002","channel":"C40"}).to_string(),
        )]);
        let mut bot = Slack::new("xoxb-fixture", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = origin;
        let mut incoming = fixture();
        incoming["event"]
            .as_object_mut()
            .unwrap()
            .remove("thread_ts");
        let Ingress::Message(inbound) = event(&bot, incoming).unwrap() else {
            panic!();
        };
        let menu = bot
            .post_menu(
                &inbound,
                "Choose",
                "main_menu",
                MenuStyle::Buttons,
                &[MenuChoice {
                    id: "yes",
                    label: "Yes",
                }],
            )
            .await
            .unwrap();
        assert_eq!(inbound.context(), crate::ChatContext::Main);
        assert_eq!(menu.thread_id(), None);
        let call = calls.recv().unwrap();
        assert_eq!(call.body["channel"], "C40");
        assert!(call.body.get("thread_ts").is_none());
        let mut payload = json!({
            "type":"block_actions","api_app_id":"A20","team":{"id":"T10"},"user":{"id":"U50"},
            "channel":{"id":"C40"},"container":{"type":"message","channel_id":"C40","message_ts":"168001.0002"},
            "message":{"ts":"168001.0002"},
            "actions":[{"type":"button","value":"yes","action_id":"main_menu:yes","block_id":"main_menu"}]
        });
        let resolve = |data: &Value| {
            let mut form = reqwest::Url::parse("https://slack.com/").unwrap();
            form.query_pairs_mut()
                .append_pair("payload", &data.to_string());
            let bytes = form.query().unwrap().as_bytes();
            bot.menu_action_at(&menu, "1531420618", &signature(bytes), bytes, TIME)
        };
        assert_eq!(resolve(&payload), Ok("yes"));
        payload["container"]["thread_ts"] = json!("168000.0001");
        assert_eq!(resolve(&payload), Err(Error::WrongDestination));
    }

    #[tokio::test]
    async fn scoped_slack_dropdown_and_button_roundtrip() {
        let (origin, calls) = server(vec![
            (
                200,
                "",
                json!({"ok":true,"ts":"168001.0003","channel":"C40"}).to_string(),
            ),
            (
                200,
                "",
                json!({"ok":true,"ts":"168001.0004","channel":"C40"}).to_string(),
            ),
        ]);
        let mut bot = Slack::new("xoxb-fixture", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = origin;
        let Ingress::Message(inbound) = event(&bot, fixture()).unwrap() else {
            panic!();
        };
        let choices = [
            MenuChoice {
                id: "fast",
                label: "Fast answer",
            },
            MenuChoice {
                id: "slow",
                label: "Thorough",
            },
        ];
        let form = |value: &Value| {
            let mut encoded = reqwest::Url::parse("https://slack.com/").unwrap();
            encoded
                .query_pairs_mut()
                .append_pair("payload", &value.to_string());
            encoded.query().unwrap().as_bytes().to_vec()
        };
        for (style, post, id) in [
            (MenuStyle::Dropdown, "168001.0003", "m1"),
            (MenuStyle::Buttons, "168001.0004", "m2"),
        ] {
            let menu = bot
                .post_menu(&inbound, "Pick detail", id, style, &choices)
                .await
                .unwrap();
            assert_eq!(menu.message_id(), post);
            assert_eq!(menu.thread_id(), Some("168000.0001"));
            let call = calls.recv().unwrap();
            assert!(call.request.starts_with("POST /api/chat.postMessage "));
            assert_eq!(call.body["channel"], "C40");
            assert_eq!(call.body["thread_ts"], "168000.0001");
            assert_eq!(call.body["blocks"][1]["block_id"], id);
            let action = match style {
                MenuStyle::Dropdown => {
                    assert_eq!(
                        call.body["blocks"][1]["elements"][0]["options"][1]["value"],
                        "slow"
                    );
                    json!({"type":"static_select","action_id":id,"block_id":id,"selected_option":{"value":"slow"}})
                }
                MenuStyle::Buttons => {
                    assert_eq!(
                        call.body["blocks"][1]["elements"][1]["action_id"],
                        "m2:slow"
                    );
                    json!({"type":"button","action_id":"m2:slow","block_id":id,"value":"slow"})
                }
            };
            let payload = json!({
                "type":"block_actions","api_app_id":"A20","team":{"id":"T10"},"user":{"id":"U50"},
                "channel":{"id":"C40"},"container":{"type":"message","channel_id":"C40","message_ts":post},
                "message":{"ts":post,"thread_ts":"168000.0001"},"actions":[action]
            });
            let body = form(&payload);
            assert_eq!(
                bot.menu_action_at(&menu, "1531420618", &signature(&body), &body, TIME),
                Ok("slow")
            );
            assert_eq!(
                bot.menu_action_at(
                    &menu,
                    "1531420618",
                    &signature(b"not that payload"),
                    &body,
                    TIME
                ),
                Err(Error::Authentication)
            );
            assert_eq!(
                bot.menu_action_at(&menu, "1531420618", &signature(&body), &body, TIME + 301),
                Err(Error::Authentication)
            );
            for (path, value) in [
                ("/user/id", "U51"),
                ("/channel/id", "C42"),
                ("/api_app_id", "A21"),
                ("/team/id", "T11"),
                ("/container/message_ts", "168001.0006"),
                ("/message/thread_ts", "168000.0002"),
                ("/actions/0/block_id", "other"),
            ] {
                let mut altered = payload.clone();
                *altered.pointer_mut(path).unwrap() = json!(value);
                let body = form(&altered);
                assert_eq!(
                    bot.menu_action_at(&menu, "1531420618", &signature(&body), &body, TIME),
                    Err(Error::WrongDestination)
                );
            }
            let mut altered = payload;
            match style {
                MenuStyle::Dropdown => {
                    altered["actions"][0]["selected_option"]["value"] = json!("missing")
                }
                MenuStyle::Buttons => {
                    altered["actions"][0]["action_id"] = json!("m2:missing");
                    altered["actions"][0]["value"] = json!("missing");
                }
            };
            let body = form(&altered);
            assert_eq!(
                bot.menu_action_at(&menu, "1531420618", &signature(&body), &body, TIME),
                Err(Error::Payload)
            );
        }
        assert!(calls.try_recv().is_err());
    }

    #[tokio::test]
    async fn hosted_image_and_regular_file_roundtrip_in_original_thread() {
        use axum::{
            Router,
            body::Bytes,
            http::{HeaderMap, Uri},
            response::IntoResponse,
        };
        let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        bot.origin = format!("http://{}", listener.local_addr().unwrap());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let router = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
            let tx = tx.clone();
            async move {
                let path = uri.path();
                let response = match path {
                    "/files-pri/a/image.png" => (200, b"\x89PNG\r\n\x1a\nimage".to_vec()),
                    "/files-pri/a/notes.txt" => (200, b"hello world".to_vec()),
                    "/api/files.getUploadURLExternal" => (
                        200,
                        serde_json::to_vec(&json!({
                            "ok": true, "upload_url": "https://files.slack.com/upload/v1/abcd",
                            "file_id": "F40"
                        }))
                        .unwrap(),
                    ),
                    "/upload/v1/abcd" => (200, b"OK".to_vec()),
                    "/api/files.completeUploadExternal" => (
                        200,
                        serde_json::to_vec(&json!({
                            "ok":true,"files":[{"id":"F40"}]
                        }))
                        .unwrap(),
                    ),
                    _ => (404, Vec::new()),
                };
                tx.send((path.to_owned(), headers, body)).unwrap();
                (
                    axum::http::StatusCode::from_u16(response.0).unwrap(),
                    response.1,
                )
                    .into_response()
            }
        });
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        for (index, (name, expected)) in [
            ("image.png", b"\x89PNG\r\n\x1a\nimage".as_slice()),
            ("notes.txt", b"hello world".as_slice()),
        ]
        .into_iter()
        .enumerate()
        {
            let mut input = fixture();
            if index == 1 {
                input["event"].as_object_mut().unwrap().remove("thread_ts");
            }
            input["event"]["subtype"] = "file_share".into();
            input["event"]["text"] = "".into();
            input["event"]["files"] = json!([{
                "name": name,
                "size": expected.len(),
                "mode": "hosted",
                "url_private_download": format!("https://files.slack.com/files-pri/a/{name}"),
            }]);
            let Ingress::Message(incoming) = event(&bot, input).unwrap() else {
                panic!("file-only Slack event was not admitted");
            };
            assert_eq!(incoming.text(), "");
            assert_eq!(incoming.attachment().unwrap().filename, name);
            let wrong = Slack::new("xoxb-other", "test-signing-key", "T11", "A20").unwrap();
            assert!(matches!(
                wrong.receive_attachment(&incoming).await,
                Err(Error::WrongDestination)
            ));
            let attachment = bot.receive_attachment(&incoming).await.unwrap().unwrap();
            assert_eq!(attachment.filename(), name);
            assert_eq!(attachment.bytes(), expected);
            let caption = if index == 0 { "Image <@U50>" } else { "" };
            assert_eq!(
                bot.reply_with_attachment_in_context(&incoming, caption, &attachment)
                    .await
                    .unwrap()
                    .message_id,
                "F40"
            );
            let (path, headers, _) = rx.recv().await.unwrap();
            assert_eq!(path, format!("/files-pri/a/{name}"));
            assert_eq!(headers["authorization"], "Bearer xoxb-test");
            let (path, headers, body) = rx.recv().await.unwrap();
            assert_eq!(path, "/api/files.getUploadURLExternal");
            assert_eq!(headers["authorization"], "Bearer xoxb-test");
            assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
            let fields: std::collections::BTreeMap<_, _> =
                url::form_urlencoded::parse(&body).into_owned().collect();
            assert_eq!(fields["filename"], name);
            assert_eq!(fields["length"], expected.len().to_string());
            let (path, headers, payload) = rx.recv().await.unwrap();
            assert_eq!(path, "/upload/v1/abcd");
            assert!(!headers.contains_key("authorization"));
            assert_eq!(payload.as_ref(), expected);
            let (path, headers, body) = rx.recv().await.unwrap();
            assert_eq!(path, "/api/files.completeUploadExternal");
            assert_eq!(headers["authorization"], "Bearer xoxb-test");
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["channel_id"], "C40");
            if index == 0 {
                assert_eq!(body["thread_ts"], "168000.0001");
            } else {
                assert!(body.get("thread_ts").is_none());
            }
            assert_eq!(body["files"][0]["id"], "F40");
            if index == 0 {
                let blocks: Value = serde_json::from_str(body["blocks"].as_str().unwrap()).unwrap();
                assert_eq!(blocks[0]["text"]["type"], "plain_text");
                assert_eq!(blocks[0]["text"]["text"], caption);
            } else {
                assert!(body.get("blocks").is_none());
            }
        }
        server.abort();
    }

    #[tokio::test]
    async fn explicit_context_posts_in_the_main_channel_without_creating_a_thread() {
        let (url, calls) = server(vec![(
            200,
            "",
            json!({"ok": true, "ts":"168000.0003"}).to_string(),
        )]);
        let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = url;
        let mut payload = fixture();
        payload["event"]
            .as_object_mut()
            .unwrap()
            .remove("thread_ts");
        let Ingress::Message(event) = event(&bot, payload).unwrap() else {
            panic!("missing main-channel event")
        };
        assert_eq!(event.context(), crate::ChatContext::Main);
        crate::Chat::respond_in_context(&bot, &event, "**Hello**")
            .await
            .unwrap();
        let call = calls.recv().unwrap();
        assert!(call.request.starts_with("POST /api/chat.postMessage "));
        assert_eq!(call.body["channel"], "C40");
        assert!(call.body.get("thread_ts").is_none());
    }

    #[tokio::test]
    async fn automatic_turn_keeps_slack_main_and_thread_posts_in_the_source_context() {
        use crate::{AgentEvent, ToolDisplay, ToolUpdate, Turn, format::ToolStatus};

        for expected_thread in [None, Some("168000.0001")] {
            let (origin, calls) = server(vec![
                (
                    200,
                    "",
                    json!({"ok":true,"channel":"C40","ts":"168000.0003"}).to_string(),
                ),
                (
                    200,
                    "",
                    json!({"ok":true,"channel":"C40","ts":"168000.0003"}).to_string(),
                ),
                (
                    200,
                    "",
                    json!({"ok":true,"channel":"C40","ts":"168000.0004"}).to_string(),
                ),
            ]);
            let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
            bot.origin = origin;
            let mut payload = fixture();
            if expected_thread.is_none() {
                payload["event"]
                    .as_object_mut()
                    .unwrap()
                    .remove("thread_ts");
            }
            let Ingress::Message(incoming) = event(&bot, payload).unwrap() else {
                panic!("missing signed message");
            };
            let mut turn = Turn::new(&bot, &incoming, ToolDisplay::default());
            for status in [ToolStatus::Running, ToolStatus::Completed] {
                turn.handle(AgentEvent::Tool(ToolUpdate::new(
                    "1",
                    "exec_command",
                    status,
                )))
                .await
                .unwrap();
            }
            turn.handle(AgentEvent::Final("**Ready**")).await.unwrap();
            let activity = calls.recv().unwrap();
            let update = calls.recv().unwrap();
            let reply = calls.recv().unwrap();
            for post in [activity, reply] {
                assert!(post.request.starts_with("POST /api/chat.postMessage "));
                assert_eq!(post.body["thread_ts"].as_str(), expected_thread);
            }
            assert!(update.request.starts_with("POST /api/chat.update "));
            assert_eq!(update.body["ts"], "168000.0003");
            assert!(update.body.get("thread_ts").is_none());
            assert!(calls.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn signed_message_replies_to_root_and_checks_installation() {
        let (url, calls) = server(vec![(
            200,
            "",
            json!({"ok":true,"ts":"168000.0003"}).to_string(),
        )]);
        let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = url;
        let Ingress::Message(incoming) = event(&bot, fixture()).unwrap() else {
            panic!("missing text event");
        };
        assert_eq!(incoming.event_id(), "Ev30");
        assert_eq!(incoming.conversation_id(), "C40");
        assert_eq!(incoming.thread_id(), Some("168000.0001"));
        assert_eq!(
            incoming.context(),
            crate::ChatContext::Thread("168000.0001")
        );
        let different = Slack::new("xoxb-other", "test-signing-key", "T11", "A20").unwrap();
        assert_eq!(
            different.reply(&incoming, "blocked").await,
            Err(Error::WrongDestination)
        );
        let wrong = event(&different, fixture()).unwrap_err();
        assert_eq!(wrong, Error::WrongDestination);
        assert_eq!(
            bot.reply(&incoming, "plain *text* <@U99> &")
                .await
                .unwrap()
                .message_id,
            "168000.0003"
        );
        let call = calls.recv().unwrap();
        assert!(call.request.starts_with("POST /api/chat.postMessage "));
        assert!(
            call.headers
                .iter()
                .any(|line| line.eq_ignore_ascii_case("authorization: Bearer xoxb-test"))
        );
        assert_eq!(call.body["thread_ts"], "168000.0001");
        assert_eq!(call.body["channel"], "C40");
        assert_eq!(call.body["mrkdwn"], false);
        assert_eq!(call.body["text"], "plain *text* &lt;@U99&gt; &amp;");
    }

    #[tokio::test]
    async fn generic_response_and_tool_preview_use_slack_markup_in_the_original_thread() {
        use crate::{
            Chat,
            format::{ToolPreview, ToolStatus},
        };
        let response = (200, "", json!({"ok":true,"ts":"168000.0003"}).to_string());
        let (origin, calls) = server(vec![response.clone(), response]);
        let mut slack = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        slack.origin = origin;
        let Ingress::Message(incoming) = event(&slack, fixture()).unwrap() else {
            panic!("missing signed message");
        };
        slack
            .respond(&incoming, "**Ready** `BUILD_OK` <@U99>")
            .await
            .unwrap();
        slack
            .show_tool(
                &incoming,
                "exec_command",
                ToolStatus::Completed,
                ToolPreview {
                    command: Some("cargo test --locked"),
                    ..ToolPreview::default()
                },
            )
            .await
            .unwrap();
        let reply = calls.recv().unwrap();
        let tool = calls.recv().unwrap();
        for call in [&reply, &tool] {
            assert_eq!(call.body["channel"], "C40");
            assert_eq!(call.body["thread_ts"], "168000.0001");
            assert_eq!(call.body["mrkdwn"], true);
            assert_eq!(call.body["link_names"], false);
        }
        let text = reply.body["text"].as_str().unwrap();
        assert!(text.starts_with("*Ready* `BUILD_OK` "));
        assert!(text.contains("&lt;") && !text.contains("<@U99>"));
        let text = tool.body["text"].as_str().unwrap();
        assert!(text.contains("💻 Terminal") && text.contains("cargo test --locked"));
        assert!(!text.contains("Output"));
    }

    #[test]
    fn signature_gate_challenge_root_message_and_bot_filter() {
        let bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        let bytes = br#"{"type":"url_verification","challenge":"test-proof"}"#;
        let signed = signature(bytes);
        assert_eq!(
            signed,
            "v0=c889883230db6a6b0db112ba692d62e4ebf0e438417f1f48367f1f7f1c029803"
        );
        assert!(
            matches!(bot.event_at("1531420618", &signed, bytes, TIME).unwrap(), Ingress::Challenge(challenge) if challenge == "test-proof")
        );
        assert_eq!(
            bot.event_at("1531420618", &signed, bytes, TIME + 301)
                .unwrap_err(),
            Error::Authentication
        );
        assert_eq!(
            bot.event_at("1531420618", &signed, bytes, TIME - 301)
                .unwrap_err(),
            Error::Authentication
        );
        assert_eq!(
            bot.event_at("1531420618", &signed, b"{}", TIME)
                .unwrap_err(),
            Error::Authentication
        );
        let mut root = fixture();
        root["event"].as_object_mut().unwrap().remove("thread_ts");
        let Ingress::Message(incoming) = event(&bot, root.clone()).unwrap() else {
            panic!("missing root");
        };
        assert_eq!(incoming.thread_id(), Some("168000.0002"));
        assert_eq!(incoming.context(), crate::ChatContext::Main);
        root["event"]["bot_id"] = json!("B90");
        assert!(matches!(event(&bot, root).unwrap(), Ingress::Ignored));
    }

    #[tokio::test]
    async fn events_api_typing_does_not_post_to_slack() {
        use crate::{Typing, TypingOutcome};
        let (url, calls) = server(vec![]);
        let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = url.clone();
        let mut other = Slack::new("xoxb-test", "test-signing-key", "T11", "A20").unwrap();
        other.origin = url;
        let Ingress::Message(incoming) = event(&bot, fixture()).unwrap() else {
            panic!("missing text event");
        };
        assert_eq!(other.typing(&incoming).await, Err(Error::WrongDestination));
        assert_eq!(bot.typing(&incoming).await, Ok(TypingOutcome::Unsupported));
        assert!(calls.try_recv().is_err());
    }

    #[tokio::test]
    async fn edits_only_the_posted_slack_reply_without_reposting() {
        let (origin, calls) = server(vec![
            (
                200,
                "",
                json!({"ok":true,"channel":"C40","ts":"168000.0003"}).to_string(),
            ),
            (
                200,
                "",
                json!({"ok":false,"error":"message_not_found"}).to_string(),
            ),
        ]);
        let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = origin.clone();
        let mut other_bot = Slack::new("xoxb-test", "test-signing-key", "T11", "A20").unwrap();
        other_bot.origin = origin;
        let Ingress::Message(to) = event(&bot, fixture()).unwrap() else {
            panic!("expected message");
        };
        let mut different = fixture();
        different["event"]["thread_ts"] = json!("168000.0123");
        let Ingress::Message(wrong_thread) = event(&bot, different).unwrap() else {
            panic!("expected message");
        };
        let posted = crate::PostedReply::new(
            &to,
            Receipt {
                message_id: "168000.0003".into(),
            },
        );
        let text = crate::format::render(Provider::Slack, "**Complete** <@U99>");
        assert!(bot.supports_edits());
        assert_eq!(
            bot.edit_formatted(&wrong_thread, &posted, &text).await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            other_bot.edit_formatted(&to, &posted, &text).await,
            Err(Error::WrongDestination)
        );
        let formatted_for_telegram = crate::format::render(Provider::Telegram, "wrong");
        assert_eq!(
            bot.edit_formatted(&to, &posted, &formatted_for_telegram)
                .await,
            Err(Error::WrongDestination)
        );
        bot.edit_formatted(&to, &posted, &text).await.unwrap();
        assert_eq!(
            bot.edit_formatted(&to, &posted, &text).await,
            Err(Error::ProviderRejected)
        );
        for call in calls.iter() {
            assert!(call.request.starts_with("POST /api/chat.update "));
            assert!(
                call.headers
                    .iter()
                    .any(|line| line.eq_ignore_ascii_case("authorization: Bearer xoxb-test"))
            );
            assert_eq!(
                call.body,
                json!({
                    "channel":"C40","ts":"168000.0003","text":"*Complete* &lt;@U99&gt;",
                    "parse":"none","link_names":false,"reply_broadcast":false
                })
            );
        }
    }

    #[tokio::test]
    async fn issued_slack_approval_reactions_preserve_actor_post_and_chat_context() {
        use crate::access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope};
        let (origin, calls) = server(vec![
            (
                200,
                "",
                json!({"ok":true,"ts":"168001.0003","channel":"C40"}).to_string(),
            ),
            (200, "", json!({"ok":true}).to_string()),
            (200, "", json!({"ok":true}).to_string()),
            (
                200,
                "",
                json!({"ok":true,"ts":"168001.0004","channel":"C40"}).to_string(),
            ),
            (200, "", json!({"ok":true}).to_string()),
            (
                200,
                "",
                json!({"ok":false,"error":"not_allowed"}).to_string(),
            ),
        ]);
        let mut bot = Slack::new("xoxb-fixture", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = origin;
        for (thread, post) in [(true, "168001.0003"), (false, "168001.0004")] {
            let mut incoming = fixture();
            if !thread {
                incoming["event"]
                    .as_object_mut()
                    .unwrap()
                    .remove("thread_ts");
            }
            let Ingress::Message(inbound) = event(&bot, incoming).unwrap() else {
                panic!();
            };
            let rules = [AccessRule {
                provider: Provider::Slack,
                conversation: "C40",
                context: if thread {
                    ContextScope::Thread("168000.0001")
                } else {
                    ContextScope::Main
                },
                sender: SenderScope::Exact("U50"),
                interaction: Interaction::Approval,
            }];
            let policy = AccessPolicy::new(&rules);
            let deny = AccessPolicy::new(&[]);
            assert!(matches!(
                bot.post_approval_reactions(&inbound, "Allow?", &deny).await,
                Err(Error::Authentication)
            ));
            assert!(calls.try_recv().is_err());
            let prompt = bot
                .post_approval_reactions(&inbound, "Allow?", &policy)
                .await
                .unwrap();
            assert_eq!(prompt.message_timestamp(), post);
            assert_eq!(prompt.original_message().context(), inbound.context());
            let sent = calls.recv().unwrap();
            assert!(sent.request.starts_with("POST /api/chat.postMessage "));
            assert_eq!(
                sent.body.get("thread_ts").and_then(Value::as_str),
                thread.then_some("168000.0001")
            );
            for name in ["white_check_mark", "x"] {
                let seed = calls.recv().unwrap();
                assert!(seed.request.starts_with("POST /api/reactions.add "));
                assert_eq!(
                    seed.body,
                    json!({"channel":"C40","name":name,"timestamp":post})
                );
            }
            assert_eq!(prompt.failed_seeds().len(), usize::from(!thread));
            let decide = |p: &Value, policy| {
                let body = serde_json::to_vec(p).unwrap();
                bot.approval_reaction_at(
                    &prompt,
                    "1531420618",
                    &signature(&body),
                    &body,
                    TIME,
                    policy,
                )
            };
            let good = json!({"type":"event_callback","team_id":"T10","api_app_id":"A20","event_id":"Ev42",
                "event":{"type":"reaction_added","user":"U50","reaction":"white_check_mark","item":{"type":"message","channel":"C40","ts":post}}});
            let hit = decide(&good, &policy).unwrap().unwrap();
            assert_eq!(hit.event_id(), "Ev42");
            assert_eq!(
                hit.authorized_decision(&policy),
                Some(ApprovalDecision::Approve)
            );
            assert_eq!(hit.authorized_decision(&deny), None);
            assert!(decide(&good, &deny).unwrap().is_none());
            let mut refusal = good.clone();
            refusal["event"]["reaction"] = json!("x");
            assert_eq!(
                decide(&refusal, &policy)
                    .unwrap()
                    .unwrap()
                    .authorized_decision(&policy),
                Some(ApprovalDecision::Deny)
            );
            for (path, v) in [
                ("/team_id", "T11"),
                ("/api_app_id", "A21"),
                ("/event/user", "U51"),
                ("/event/item/type", "file"),
                ("/event/item/channel", "C41"),
                ("/event/item/ts", "168001.0005"),
                ("/event/reaction", "wave"),
                ("/event/type", "reaction_removed"),
            ] {
                let mut p = good.clone();
                *p.pointer_mut(path).unwrap() = json!(v);
                assert!(decide(&p, &policy).unwrap().is_none());
            }
            let body = serde_json::to_vec(&good).unwrap();
            assert!(matches!(
                bot.approval_reaction_at(
                    &prompt,
                    "1531420618",
                    &signature(b"tampered"),
                    &body,
                    TIME,
                    &policy
                ),
                Err(Error::Authentication)
            ));
            assert!(matches!(
                bot.approval_reaction_at(
                    &prompt,
                    "1531420618",
                    &signature(&body),
                    &body,
                    TIME + 301,
                    &policy
                ),
                Err(Error::Authentication)
            ));
        }
        assert!(calls.try_recv().is_err());
    }
}
