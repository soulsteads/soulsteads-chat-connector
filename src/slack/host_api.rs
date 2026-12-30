//! Slack Web API operations for hosts that own scheduling and delivery policy.
use crate::bot_http::{self, BotHttp, Platform, RateLimitRetry};
use reqwest::Url;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

mod activity;
mod rich_text;
pub use activity::{
    SlackActivity, SlackActivityMessage, SlackToolPage, SlackToolRow, activity_text,
    render_activity,
};
pub use rich_text::{SlackRichTextBlock, SlackRichTextSection, SlackRichTextSpan};

/// Prepare ordinary host replies. Split source before rendering so Slack
/// entity escaping cannot cut a markup entity at a message boundary.
pub fn split_host_reply(text: &str) -> Vec<String> {
    crate::format::split_markdown(text, 3900)
        .into_iter()
        .map(|chunk| {
            crate::format::reply_markup::render(&chunk, crate::format::Syntax::SlackMrkdwn)
                .unwrap_or_else(|| escape_slack_text(&chunk))
        })
        .collect()
}

const FILE_LIMIT: usize = 256 * 1024;
const MAX_FILES: usize = 4;

/// Sanitized provider failures. Never includes credentials, URLs or provider text.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SlackHostError {
    #[error(transparent)]
    Http(#[from] bot_http::Error),
    #[error("Slack rejected the app token or Socket Mode configuration: {0}")]
    Credential(&'static str),
    #[error("Slack gateway requires bots.info (users:read) to verify its app")]
    BotsInfo(#[source] Box<SlackHostError>),
    #[error("Slack {method} rejected request ({status}: {reason})")]
    Rejected {
        method: &'static str,
        status: u16,
        reason: &'static str,
    },
    #[error("{0}")]
    Protocol(&'static str),
    #[error("Unsafe Slack transport URL")]
    UnsafeUrl,
    #[error(transparent)]
    Upgrade(#[from] crate::websocket::ConnectError),
}

impl SlackHostError {
    pub fn is_terminal_credential_error(&self) -> bool {
        matches!(self, Self::Credential(_))
    }
}

/// Scripted endpoints may use a loopback HTTP origin. Production uses Slack's
/// fixed HTTPS API. Discovered URLs are always checked separately.
pub struct SlackWebApi<'a> {
    base: &'a str,
    token: &'a str,
    origin: Url,
    rate_limit_retry: Option<RateLimitRetry>,
}

/// A bot identity obtained directly from Slack's configured Web API, not from
/// an event, caller-supplied fields, or unverified Socket Mode hello.
#[derive(Clone)]
pub struct SlackIdentity {
    account: Arc<Account>,
    bot: String,
    workspace: String,
    app: Option<String>,
    verified_bot_id: Option<String>,
    username: String,
}

struct Account {
    base: String,
    token: String,
}

impl SlackIdentity {
    pub fn bot_user_id(&self) -> &str {
        &self.bot
    }
    pub fn workspace_id(&self) -> &str {
        &self.workspace
    }
    pub fn app_id(&self) -> Option<&str> {
        self.app.as_deref()
    }
    pub fn username(&self) -> &str {
        &self.username
    }

    /// Compare independently verified installation identities without comparing
    /// or exposing their credentials. Both must have been obtained with app
    /// verification. Equality is not authorization to use either credential,
    /// and does not verify an app-level token or establish a socket.
    pub fn same_verified_installation(&self, other: &Self) -> bool {
        self.account.base == other.account.base
            && self.bot == other.bot
            && self.workspace == other.workspace
            && self.app.is_some()
            && self.app == other.app
            && self.verified_bot_id.is_some()
            && self.verified_bot_id == other.verified_bot_id
    }

    pub(super) fn belongs_to(&self, api: &SlackWebApi<'_>) -> bool {
        self.account.base == api.origin.as_str() && self.account.token == api.token
    }
}

/// Outbound Slack message content. Use [`Self::rich_text`] for typed literal
/// blocks, or the public fields for already rendered content.
pub struct SlackRenderedMessage<'a> {
    pub text: &'a str,
    pub blocks: Option<Value>,
    pub mrkdwn: Option<bool>,
}

/// A one-use menu definition. The host allocates UI handles and binds the
/// receipt to the pending choice; Slack's block encoding lives here.
pub struct SlackSelectMenu<'a> {
    pub block_id: &'a str,
    pub action_id: &'a str,
    pub placeholder: &'a str,
    pub options: &'a [(&'a str, &'a str)],
}

/// Up to five private buttons. Each option is a plain label and opaque handle.
pub struct SlackButtonMenu<'a> {
    pub block_id: &'a str,
    pub action_prefix: &'a str,
    pub options: &'a [(&'a str, &'a str)],
}

/// Opaque attachments from an authenticated socket event. Not independently
/// forgeable from a URL in the consuming host.
pub struct SlackTextFiles {
    files: Vec<Value>,
    identity: SlackIdentity,
}

impl SlackTextFiles {
    pub(super) fn from_event(files: &Value, identity: &SlackIdentity) -> Option<Self> {
        files
            .as_array()
            .filter(|files| !files.is_empty())
            .map(|files| Self {
                files: files.clone(),
                identity: identity.clone(),
            })
    }
}

pub(super) fn field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().filter(|value| !value.is_empty())
}

/// Slack Web API's six-decimal message timestamp (never parsed as a float).
pub fn slack_host_timestamp(value: &str) -> bool {
    value.split_once('.').is_some_and(|(seconds, micros)| {
        !seconds.is_empty()
            && seconds.len() <= 20
            && micros.len() == 6
            && seconds
                .bytes()
                .chain(micros.bytes())
                .all(|c| c.is_ascii_digit())
    })
}

pub fn escape_slack_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn loopback(url: &Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

fn clean(url: &Url) -> bool {
    url.username().is_empty() && url.password().is_none() && url.fragment().is_none()
}

impl<'a> SlackWebApi<'a> {
    pub fn new(base: &'a str, token: &'a str) -> Result<Self, SlackHostError> {
        let origin = Url::parse(base).map_err(|_| SlackHostError::UnsafeUrl)?;
        if !clean(&origin)
            || !((origin.scheme() == "https"
                && origin.host_str() == Some("slack.com")
                && origin.port().is_none())
                || (origin.scheme() == "http" && loopback(&origin)))
        {
            return Err(SlackHostError::UnsafeUrl);
        }
        Ok(Self {
            base,
            token,
            origin,
            rate_limit_retry: None,
        })
    }

    /// Opt ordinary Web API calls into HTTP 429 retries; single POSTs are unchanged.
    pub fn with_rate_limit_retry(mut self, policy: RateLimitRetry) -> Self {
        self.rate_limit_retry = Some(policy);
        self
    }

    fn http(&self) -> BotHttp<'_> {
        self.http_with_token(self.token)
    }

    fn http_with_token<'b>(&'b self, token: &'b str) -> BotHttp<'b> {
        let http = BotHttp::new(Platform::Slack, self.base, token);
        match self.rate_limit_retry {
            Some(policy) => http.with_rate_limit_retry(policy),
            None => http,
        }
    }

    async fn call(
        &self,
        method: &str,
        endpoint: &'static str,
        body: Value,
    ) -> Result<Value, SlackHostError> {
        let response = self.http().json(method, endpoint, body).await?;
        check_response(endpoint, response.status, &response.body)?;
        Ok(response.body)
    }

    pub(super) async fn message_permalink(
        &self,
        channel: &str,
        message: &str,
    ) -> Result<Value, SlackHostError> {
        let endpoint = "chat.getPermalink";
        let api = BotHttp::new(Platform::Slack, self.base, self.token);
        let response = tokio::time::timeout(
            Duration::from_secs(4),
            api.json(
                "GET",
                endpoint,
                json!({"channel":channel,"message_ts":message}),
            ),
        )
        .await
        .map_err(|_| SlackHostError::Protocol("Slack permalink verification timed out"))??;
        check_response(endpoint, response.status, &response.body)?;
        Ok(response.body)
    }

    pub async fn identify(&self, verify_app: bool) -> Result<SlackIdentity, SlackHostError> {
        let reply = self.call("POST", "auth.test", json!({})).await?;
        let bot = field(&reply, "user_id").ok_or(SlackHostError::Protocol(
            "Slack auth.test missing bot user or workspace ID",
        ))?;
        let workspace = field(&reply, "team_id").ok_or(SlackHostError::Protocol(
            "Slack auth.test missing bot user or workspace ID",
        ))?;
        let (app, verified_bot_id) = if verify_app {
            let id = field(&reply, "bot_id")
                .ok_or(SlackHostError::Protocol("Slack auth.test missing bot ID"))?;
            let response = self
                .call("GET", "bots.info", json!({"bot":id}))
                .await
                .map_err(|error| SlackHostError::BotsInfo(Box::new(error)))?;
            if response["bot"]["id"].as_str() != Some(id) {
                return Err(SlackHostError::Protocol(
                    "Slack bot information did not match",
                ));
            }
            (
                Some(
                    field(&response["bot"], "app_id")
                        .ok_or(SlackHostError::Protocol("Slack bots.info missing app ID"))?
                        .to_owned(),
                ),
                Some(id.to_owned()),
            )
        } else {
            (None, None)
        };
        Ok(SlackIdentity {
            account: Arc::new(Account {
                base: self.origin.to_string(),
                token: self.token.into(),
            }),
            bot: bot.into(),
            workspace: workspace.into(),
            app,
            verified_bot_id,
            username: field(&reply, "username").unwrap_or_default().into(),
        })
    }

    pub(super) async fn discover_host_socket(
        &self,
        app_token: &str,
    ) -> Result<Url, SlackHostError> {
        let reply = self
            .http_with_token(app_token)
            .json("POST", "apps.connections.open", Value::Null)
            .await?;
        check_response("apps.connections.open", reply.status, &reply.body)?;
        self.target(
            field(&reply.body, "url")
                .ok_or(SlackHostError::Protocol("Slack socket URL missing"))?,
            true,
        )
    }

    fn target(&self, value: &str, socket: bool) -> Result<Url, SlackHostError> {
        let url = Url::parse(value)
            .map_err(|_| SlackHostError::Protocol("Invalid Slack transport URL"))?;
        let host = url.host_str().unwrap_or_default();
        let production = if socket {
            url.scheme() == "wss" && host.ends_with(".slack.com")
        } else {
            url.scheme() == "https" && host == "files.slack.com"
        } && url.port().is_none();
        let fixture = self.origin.scheme() == "http"
            && loopback(&url)
            && self.origin.host_str() == Some(host)
            && url.scheme() == if socket { "ws" } else { "http" };
        if (!production && !fixture) || !clean(&url) {
            return Err(SlackHostError::UnsafeUrl);
        }
        Ok(url)
    }

    pub async fn post(
        &self,
        channel: &str,
        thread: &str,
        message: SlackRenderedMessage<'_>,
    ) -> Result<String, SlackHostError> {
        let body = message.post_body(channel, thread);
        let posted = self.call("POST", "chat.postMessage", body).await?;
        receipt(&posted, "ts", "Slack post timestamp missing")
    }

    pub async fn update(
        &self,
        channel: &str,
        ts: &str,
        message: SlackRenderedMessage<'_>,
    ) -> Result<(), SlackHostError> {
        let body = message.update_body(channel, ts);
        self.call("POST", "chat.update", body).await?;
        Ok(())
    }

    /// Best-effort indicator. Never waits in the ordinary rate-limit retry lane.
    pub async fn set_thread_status(
        &self,
        channel: &str,
        thread: &str,
        status: &str,
    ) -> Result<(), SlackHostError> {
        if thread.is_empty() {
            return Ok(());
        }
        const BUDGET: Duration = Duration::from_millis(500);
        let endpoint = "assistant.threads.setStatus";
        let http = self.http();
        let posts = http.single_posts(Duration::from_secs(40))?;
        let request = posts.prepare(
            endpoint,
            &json!({"channel_id":channel,"thread_ts":thread,"status":status}),
        )?;
        let response = tokio::time::timeout(BUDGET, request.send())
            .await
            .map_err(|_| SlackHostError::Protocol("Slack thread status timed out"))?
            .map_err(|_| SlackHostError::Protocol("Slack thread status transport failed"))?;
        let status = response.status();
        let body = tokio::time::timeout(BUDGET, response.json())
            .await
            .map_err(|_| SlackHostError::Protocol("Slack thread status response timed out"))??;
        check_response(endpoint, status, &body)
    }

    /// No retries or redirects. Receipt validation is required only for a menu
    /// that the host will arm after the private post.
    pub async fn post_ephemeral(
        &self,
        channel: &str,
        thread: &str,
        user: &str,
        text: &str,
        menu: Option<SlackSelectMenu<'_>>,
    ) -> Result<Option<String>, SlackHostError> {
        let elements = menu.map(|menu| {
            let options: Vec<_> = menu.options.iter().map(|(label, value)|
                json!({"text":{"type":"plain_text","text":label},"value":value})).collect();
            (
                menu.block_id,
                json!([
                    {"type":"static_select","action_id":menu.action_id,
                    "placeholder":{"type":"plain_text","text":menu.placeholder},"options":options}
                ]),
            )
        });
        self.post_ephemeral_content(channel, thread, user, text, elements)
            .await
    }

    /// Send native buttons to one user. A confirmed provider message timestamp
    /// is required before the host may arm a pending selection.
    pub async fn post_ephemeral_buttons(
        &self,
        channel: &str,
        thread: &str,
        user: &str,
        text: &str,
        menu: SlackButtonMenu<'_>,
    ) -> Result<String, SlackHostError> {
        let valid = |field: &str, max: usize| {
            !field.trim().is_empty()
                && field.encode_utf16().count() <= max
                && !field.chars().any(char::is_control)
        };
        if (thread.is_empty() && !direct_channel(channel))
            || (!thread.is_empty() && !slack_host_timestamp(thread))
            || text.trim().is_empty()
            || text.encode_utf16().count() > 3000
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
            || !valid(menu.block_id, 255)
            || !valid(menu.action_prefix, 128)
            || menu.options.is_empty()
            || menu.options.len() > 5
            || menu.options.iter().enumerate().any(|(i, (label, value))| {
                !valid(label, 75)
                    || !valid(value, 64)
                    || !value.is_ascii()
                    || menu.options[..i]
                        .iter()
                        .any(|(_, previous)| previous == value)
            })
        {
            return Err(SlackHostError::Protocol(
                "Slack private buttons are invalid",
            ));
        }
        let elements: Vec<_> = menu
            .options
            .iter()
            .map(|(label, value)| {
                json!({"type":"button","action_id":format!("{}:{value}",menu.action_prefix),
                   "text":{"type":"plain_text","text":label},"value":value})
            })
            .collect();
        self.post_ephemeral_content(
            channel,
            thread,
            user,
            text,
            Some((menu.block_id, elements.into())),
        )
        .await?
        .ok_or(SlackHostError::Protocol(
            "Slack button message receipt missing",
        ))
    }

    async fn post_ephemeral_content(
        &self,
        channel: &str,
        thread: &str,
        user: &str,
        text: &str,
        blocks: Option<(&str, Value)>,
    ) -> Result<Option<String>, SlackHostError> {
        let mut body = json!({"channel":channel,"user":user,"text":escape_slack_text(text),
            "parse":"none","link_names":false,"mrkdwn":false});
        destination(&mut body, thread);
        let expects_receipt = blocks.is_some();
        if let Some((block_id, elements)) = blocks {
            body["blocks"] = json!([
                {"type":"section","text":{"type":"plain_text","text":text}},
                {"type":"actions","block_id":block_id,"elements":elements}
            ]);
        }
        let endpoint = "chat.postEphemeral";
        let http = self.http();
        let posts = http.single_posts(Duration::from_secs(3))?;
        let response = posts
            .prepare(endpoint, &body)?
            .send()
            .await
            .map_err(|_| SlackHostError::Protocol("Slack private reply not confirmed"))?;
        let status = response.status();
        let body = response.json().await?;
        check_response(endpoint, status, &body)?;
        expects_receipt
            .then(|| receipt(&body, "message_ts", "Slack picker message receipt missing"))
            .transpose()
    }

    pub async fn upload(
        &self,
        channel: &str,
        thread: &str,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<(), SlackHostError> {
        let slot = self
            .call(
                "POST",
                "files.getUploadURLExternal",
                json!({"filename":name,"length":bytes.len()}),
            )
            .await?;
        let id = field(&slot, "file_id")
            .ok_or(SlackHostError::Protocol("Slack upload file ID missing"))?;
        let url = self.target(
            field(&slot, "upload_url")
                .ok_or(SlackHostError::Protocol("Slack upload URL missing"))?,
            false,
        )?;
        // The signed upload URL authorizes only this upload. No bot token.
        let response = bot_http::client(Duration::from_secs(40))?
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(bytes)
            .send()
            .await
            .map_err(|_| SlackHostError::Protocol("Slack upload transport failed"))?;
        if !response.status().is_success() {
            return Err(SlackHostError::Protocol("Slack upload rejected"));
        }
        let mut body = json!({"files":[{"id":id,"title":name}],"channel_id":channel});
        destination(&mut body, thread);
        self.call("POST", "files.completeUploadExternal", body)
            .await?;
        Ok(())
    }

    /// Download only after host policy admits the event. Four text files share
    /// a 256 KiB budget across declared length and streamed bytes.
    pub async fn download_text_files(
        &self,
        files: &SlackTextFiles,
    ) -> Result<Vec<(String, String)>, SlackHostError> {
        if !files.identity.belongs_to(self) {
            return Err(SlackHostError::UnsafeUrl);
        }
        if files.files.len() > MAX_FILES {
            return Err(SlackHostError::Protocol(
                "Slack accepts up to four text attachments per message",
            ));
        }
        let mut output = Vec::new();
        let mut remaining = FILE_LIMIT;
        let client = bot_http::client(Duration::from_secs(40))?;
        for file in &files.files {
            let mime = file["mimetype"].as_str().unwrap_or_default();
            if !(mime.starts_with("text/")
                || matches!(mime, "application/json" | "application/xml"))
            {
                return Err(SlackHostError::Protocol(
                    "Slack inbound attachments must be UTF-8 text",
                ));
            }
            if file["size"]
                .as_u64()
                .is_some_and(|size| size > remaining as u64)
            {
                return Err(SlackHostError::Protocol(
                    "Slack attachment byte limit exceeded",
                ));
            }
            let url = self.target(
                field(file, "url_private_download")
                    .or_else(|| field(file, "url_private"))
                    .ok_or(SlackHostError::Protocol("Slack attachment URL missing"))?,
                false,
            )?;
            let response = client
                .get(url)
                .bearer_auth(self.token)
                .send()
                .await
                .map_err(|_| SlackHostError::Protocol("Slack attachment download failed"))?;
            if !response.status().is_success()
                || response
                    .content_length()
                    .is_some_and(|size| size > remaining as u64)
            {
                return Err(SlackHostError::Protocol(
                    "Slack attachment download rejected or too large",
                ));
            }
            let bytes =
                bot_http::read_body(response, remaining)
                    .await
                    .map_err(|error| match error {
                        bot_http::Error::BodyLimit => {
                            SlackHostError::Protocol("Slack attachment byte limit exceeded")
                        }
                        _ => SlackHostError::Protocol("Slack attachment download interrupted"),
                    })?;
            remaining -= bytes.len(); // The shared reader enforces this exact upper bound.
            let content = String::from_utf8(bytes)
                .map_err(|_| SlackHostError::Protocol("Slack attachment is not UTF-8"))?;
            let name = file["name"]
                .as_str()
                .unwrap_or("attachment")
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect();
            output.push((name, content));
        }
        Ok(output)
    }
}

impl<'a> SlackRenderedMessage<'a> {
    /// Encode typed blocks and use `text` as the already escaped, non-Markdown
    /// fallback. Absent rich content sends an explicit `blocks: null` for
    /// compatibility with callers that post or edit a fallback-only message.
    pub fn rich_text(text: &'a str, blocks: Option<&[SlackRichTextBlock]>) -> Self {
        Self {
            text,
            blocks: Some(match blocks {
                Some(blocks) => {
                    Value::Array(blocks.iter().map(SlackRichTextBlock::encode).collect())
                }
                None => Value::Null,
            }),
            mrkdwn: Some(false),
        }
    }

    /// Build the Slack post body without making a request.
    pub fn post_body(self, channel: &str, thread: &str) -> Value {
        let mut body = self.body(channel);
        destination(&mut body, thread);
        body["unfurl_links"] = json!(false);
        body["unfurl_media"] = json!(false);
        body
    }

    /// Build the Slack edit body. The existing post retains its thread.
    pub fn update_body(self, channel: &str, ts: &str) -> Value {
        let mut body = self.body(channel);
        body["ts"] = json!(ts);
        body
    }

    fn body(self, channel: &str) -> Value {
        let mut body = json!({"channel":channel,"text":self.text,"parse":"none"});
        if let Some(blocks) = self.blocks {
            body["blocks"] = blocks;
        }
        if let Some(mrkdwn) = self.mrkdwn {
            body["mrkdwn"] = json!(mrkdwn);
        }
        body
    }
}

pub(super) fn direct_channel(channel: &str) -> bool {
    channel.strip_prefix('D').is_some_and(|id| {
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    })
}

fn destination(body: &mut Value, thread: &str) {
    if !thread.is_empty() {
        body["thread_ts"] = json!(thread);
    }
}

fn receipt(body: &Value, key: &str, missing: &'static str) -> Result<String, SlackHostError> {
    field(body, key)
        .filter(|ts| slack_host_timestamp(ts))
        .map(str::to_owned)
        .ok_or(SlackHostError::Protocol(missing))
}

fn check_response(method: &'static str, status: u16, body: &Value) -> Result<(), SlackHostError> {
    if (200..300).contains(&status) && body["ok"] == true {
        return Ok(());
    }
    let reason = match body["error"].as_str() {
        Some("invalid_auth") => "invalid_auth",
        Some("not_authed") => "not_authed",
        Some("token_revoked") => "token_revoked",
        Some("account_inactive") => "account_inactive",
        Some("missing_scope") => "missing_scope",
        Some("not_allowed_token_type") => "not_allowed_token_type",
        Some("not_in_channel") => "not_in_channel",
        Some("channel_not_found") => "channel_not_found",
        Some("invalid_arguments") => "invalid_arguments",
        Some("not_allowed") => "not_allowed",
        _ => "unrecognized response",
    };
    if method == "apps.connections.open"
        && matches!(
            reason,
            "invalid_auth"
                | "not_authed"
                | "token_revoked"
                | "account_inactive"
                | "missing_scope"
                | "not_allowed_token_type"
                | "not_allowed"
        )
    {
        return Err(SlackHostError::Credential(reason));
    }
    Err(SlackHostError::Rejected {
        method,
        status,
        reason,
    })
}

#[cfg(test)]
mod host_reply_tests {
    use super::split_host_reply;

    #[test]
    fn fallback_escapes_literal_mentions_after_source_chunking() {
        let input = format!("{}<@U1>", "&".repeat(3900));
        let chunks = split_host_reply(&input);
        assert_eq!(chunks, ["&amp;".repeat(3900), "&lt;@U1&gt;".into()]);
        assert_eq!(split_host_reply("**Ready** & more"), ["*Ready* &amp; more"]);
    }
}
