//! Telegram Bot API polling and plain-text replies.
use crate::{Destination, Error, Message, Provider, Receipt, Reply, check_text, http};
use reqwest::Client;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const MAX_READINESS_RESPONSE: usize = 32 * 1024;

mod address;
mod choices;
mod commands;
mod deferred;
mod host_commands;
mod host_inbound;
pub use host_commands::{
    BotCommand, BotCommandList, BotCommandScope, BotCommandSource, BotPrivateMenuOutcome,
    BotPrivateMenuScope,
};
mod host_activity;
mod host_menu;
mod host_text;
mod media;
mod reactions;
mod reply_text;
pub(crate) use address::MentionMetadata;
pub use address::{TelegramAddress, TelegramCommandAddress, parse_command_address};
pub use choices::{
    TelegramChoice, TelegramChoiceCallback, TelegramInteractiveBatch, TelegramInteractiveEvent,
    TelegramPendingMenu,
};
pub use commands::TelegramCommandScope;
pub use host_activity::{BotActivity, BotToolLine, BotToolPage};
pub use host_inbound::{
    BotCallback, BotIdentity, BotInboundAttachment, BotInboundMessage, BotLegacyMessage,
    BotMessageContext, BotMessageText, BotReplyContext, BotScalar, BotSender, BotUpdate,
    BotUpdateBatch, BotUpdateBatchWithReactions, BotUpdateWithReaction,
};
pub use host_menu::{
    BotInlineButton, BotMenu, BotMenuChat, BotMenuChoice, BotMenuMessage, BotMenuPreview,
    BotMenuReply, BotMessageReceipt,
};
pub use host_text::{BotText, BotTextEntity, BotTextFallback, BotTextFormat};
pub(crate) use media::TelegramAttachment;
pub use reactions::{
    BotApprovalReaction, TelegramApprovalBatch, TelegramApprovalDecision, TelegramApprovalEvent,
    TelegramApprovalReaction, TelegramPendingReactionApproval,
};
pub use reply_text::{BotReplyChunk, prepare_host_reply};

/// Host-managed Bot API wire access. Unlike [`Telegram`], this returns raw
/// provider values, does not track an offset, and does not admit events or arm
/// receipts. The endpoint must come from trusted host configuration.
pub struct BotApi<'a> {
    http: crate::bot_http::BotHttp<'a>,
    base: &'a str,
    token: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ApiRejection {
    InvalidFormatting,
    ReplyTargetMissing,
    EditTargetMissing,
    EditNotPermitted,
    Unchanged,
    DeleteTargetMissing,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BotApiError {
    #[error(transparent)]
    Http(#[from] crate::bot_http::Error),
    #[error("telegram API rejected request ({status})")]
    Rejected {
        status: u16,
        rejection: Option<ApiRejection>,
    },
    #[error("Telegram Bot API request exceeded its time budget")]
    Timeout,
    #[error("Telegram Bot API response was not acknowledged")]
    Unacknowledged,
    #[error("Telegram Bot API response was malformed")]
    Malformed,
    #[error("Telegram text entity does not match the prepared text")]
    InvalidTextEntity,
    #[error("Telegram attachment exceeds size limit")]
    AttachmentLimit,
    #[error("Telegram file path missing")]
    MissingFilePath,
    #[error("Unsafe Telegram attachment path")]
    UnsafeFilePath,
    #[error("Telegram file transport failed")]
    FileTransport,
    #[error("Telegram file download rejected")]
    FileRejected,
    #[error("Telegram file exceeds size limit")]
    FileLimit,
    #[error("Telegram file read failed")]
    FileRead,
}

impl BotApiError {
    pub fn rejection(&self) -> Option<ApiRejection> {
        match self {
            Self::Rejected { rejection, .. } => *rejection,
            _ => None,
        }
    }
}

/// A permissive API result is not evidence of an acknowledged send.
pub struct BotApiReply {
    pub result: Value,
    pub acknowledged: bool,
}

/// Strict, non-retrying approval-preview send result. The caller must still
/// validate the returned message against its expected identity and content.
#[derive(PartialEq, Eq)]
pub enum ApprovalPreview {
    Sent(Value),
    MissingParent,
}

/// Telegram operations with host-supplied presentation and routing fields.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub enum BotOperation {
    SendMessage,
    EditMessage,
    DeleteMessage,
    AnswerCallback,
    EditReplyMarkup,
}

const REPLY_TARGET_MISSING: &str = "Bad Request: message to be replied not found";

impl<'a> BotApi<'a> {
    pub fn new(base: &'a str, token: &'a str) -> Self {
        Self {
            http: crate::bot_http::BotHttp::new(crate::bot_http::Platform::Telegram, base, token),
            base,
            token,
        }
    }

    /// Opt ordinary calls into HTTP 429 retries; single-attempt sessions are unchanged.
    pub fn with_rate_limit_retry(mut self, policy: crate::bot_http::RateLimitRetry) -> Self {
        self.http = self.http.with_rate_limit_retry(policy);
        self
    }

    /// Ordinary Bot API handling. Preserve `result` for legacy hosts even when
    /// the envelope omits `ok`; receipt consumers must require `acknowledged`.
    pub async fn request(
        &self,
        method: &str,
        endpoint: &str,
        body: Value,
    ) -> Result<BotApiReply, BotApiError> {
        let reply = self.http.json(method, endpoint, body).await?;
        bot_api_reply(method, endpoint, reply)
    }

    pub async fn call(
        &self,
        operation: BotOperation,
        body: Value,
    ) -> Result<BotApiReply, BotApiError> {
        let endpoint = match operation {
            BotOperation::SendMessage => "sendMessage",
            BotOperation::EditMessage => "editMessageText",
            BotOperation::DeleteMessage => "deleteMessage",
            BotOperation::AnswerCallback => "answerCallbackQuery",
            BotOperation::EditReplyMarkup => "editMessageReplyMarkup",
        };
        self.request("POST", endpoint, body).await
    }

    /// Non-consuming identity and webhook check for a host-owned poller. The
    /// host decides whether this positive bot ID may inherit a prior cursor.
    pub async fn check_polling(&self) -> Result<(i64, TelegramReadiness), BotApiError> {
        tokio::time::timeout(Duration::from_secs(10), async {
            let identity = self.identity().await?;
            if !identity.acknowledged || identity.is_bot != Some(true) {
                return Err(BotApiError::Unacknowledged);
            }
            let id = identity
                .id
                .as_ref()
                .and_then(BotScalar::as_i64)
                .filter(|id| *id > 0)
                .ok_or(BotApiError::Malformed)?;
            let webhook = self.request("POST", "getWebhookInfo", json!({})).await?;
            if !webhook.acknowledged {
                return Err(BotApiError::Unacknowledged);
            }
            match webhook.result["url"].as_str() {
                Some("") => Ok((id, TelegramReadiness::PollingReady)),
                Some(_) => Ok((id, TelegramReadiness::ActiveWebhook)),
                None => Err(BotApiError::Malformed),
            }
        })
        .await
        .map_err(|_| BotApiError::Timeout)?
    }

    pub async fn delete_webhook(&self, drop_pending: bool) -> Result<BotApiReply, BotApiError> {
        self.request(
            "POST",
            "deleteWebhook",
            json!({"drop_pending_updates": drop_pending}),
        )
        .await
    }

    /// Preserve raw update order and expose acknowledgment separately. The
    /// caller alone owns when/if it acknowledges updates with the next offset.
    pub async fn poll_raw(
        &self,
        offset: Option<i64>,
        wait_seconds: u8,
        allow_callbacks: bool,
    ) -> Result<BotApiReply, BotApiError> {
        self.poll_host_raw(offset, wait_seconds, allow_callbacks, false)
            .await
            .map(|(reply, _)| reply)
    }

    async fn poll_host_raw(
        &self,
        offset: Option<i64>,
        wait_seconds: u8,
        allow_callbacks: bool,
        allow_approval_reactions: bool,
    ) -> Result<(BotApiReply, bool), BotApiError> {
        let mut updates = vec!["message"];
        if allow_callbacks {
            updates.push("callback_query");
        }
        if allow_approval_reactions {
            updates.push("message_reaction");
        }
        let wire = self
            .http
            .json(
                "POST",
                "getUpdates",
                updates_query(offset, wait_seconds, &updates),
            )
            .await?;
        // Keep the historical acknowledgement projection for ordinary rows.
        // A contradictory success/error envelope cannot supply reaction facts.
        let reaction_acknowledged = wire.status == 200
            && wire.body["ok"] == true
            && wire.body.get("error_code").is_none()
            && wire.body.get("parameters").is_none();
        Ok((
            bot_api_reply("POST", "getUpdates", wire)?,
            reaction_acknowledged,
        ))
    }

    /// One non-retry HTTP session for best-effort typing refreshes.
    pub fn typing_session(&self) -> Result<BotTyping<'_>, BotApiError> {
        Ok(BotTyping(self.http.single_posts(Duration::from_secs(2))?))
    }

    /// Start a Tokio task that refreshes typing every four seconds for the
    /// supplied chat and topic. Keep the guard for as long as typing is visible.
    pub fn start_typing(
        &self,
        chat: &str,
        topic: Option<i64>,
    ) -> Result<crate::bot_http::TypingRefresh, BotApiError> {
        let request = self.typing_session()?.prepare(chat, topic)?;
        Ok(request.refresh_typing(Duration::from_secs(4)))
    }

    /// One non-retry HTTP session for command-menu reconciliation.
    pub fn command_menu(&self) -> Result<BotCommandMenu<'_>, BotApiError> {
        Ok(BotCommandMenu(
            self.http.single_posts(Duration::from_secs(40))?,
        ))
    }

    pub async fn send_approval_preview(
        &self,
        body: &Value,
    ) -> Result<ApprovalPreview, BotApiError> {
        let response = self
            .http
            .single_posts(Duration::from_secs(5))?
            .prepare("sendMessage", body)?
            .send()
            .await?;
        let status = response.status();
        if !matches!(status, 200 | 400) {
            return Err(BotApiError::Unacknowledged);
        }
        let bytes = response.bytes().await?;
        let envelope: PreviewEnvelope =
            serde_json::from_slice(&bytes).map_err(|_| BotApiError::Malformed)?;
        match (status, envelope) {
            (
                200,
                PreviewEnvelope {
                    ok: true,
                    result: Some(message),
                    error_code: None,
                    parameters: None,
                    ..
                },
            ) => Ok(ApprovalPreview::Sent(message)),
            (
                400,
                PreviewEnvelope {
                    ok: false,
                    result: None,
                    error_code: Some(code),
                    parameters: None,
                    description: Some(reason),
                },
            ) if code.as_i64() == Some(400) && reason == REPLY_TARGET_MISSING => {
                Ok(ApprovalPreview::MissingParent)
            }
            _ => Err(BotApiError::Unacknowledged),
        }
    }

    /// Returns the provider-relative path and bytes, not a URL or local file.
    /// Selecting, storing, and presenting the attachment is the host's job.
    pub async fn download_file(
        &self,
        file_id: &Value,
        maximum: u64,
    ) -> Result<(String, Vec<u8>), BotApiError> {
        let file = self
            .request("POST", "getFile", json!({"file_id":file_id}))
            .await?
            .result;
        if file["file_size"]
            .as_u64()
            .is_some_and(|size| size > maximum)
        {
            return Err(BotApiError::AttachmentLimit);
        }
        let path = file["file_path"]
            .as_str()
            .ok_or(BotApiError::MissingFilePath)?;
        if path.is_empty()
            || path.len() > 2048
            || path.contains(['\\', '?', '#', '%'])
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(BotApiError::UnsafeFilePath);
        }
        // The same configured origin already passed validation in getFile.
        let mut url = url::Url::parse(self.base).map_err(|_| crate::bot_http::Error::BaseUrl)?;
        url.set_path(&format!(
            "{}/file/bot{}/{}",
            url.path().trim_end_matches('/'),
            self.token,
            path
        ));
        let mut response = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(40))
            .build()
            .map_err(|_| crate::bot_http::Error::Client)?
            .get(url)
            .send()
            .await
            .map_err(|_| BotApiError::FileTransport)?;
        if !response.status().is_success() {
            return Err(BotApiError::FileRejected);
        }
        if response.content_length().is_some_and(|size| size > maximum) {
            return Err(BotApiError::FileLimit);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| BotApiError::FileRead)? {
            if chunk.len() as u64 > maximum - bytes.len() as u64 {
                return Err(BotApiError::FileLimit);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((path.to_owned(), bytes))
    }

    pub async fn send_document(
        &self,
        chat: &str,
        thread: Option<&str>,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<(), BotApiError> {
        let mut fields = vec![("chat_id", chat)];
        if let Some(thread) = thread {
            fields.push(("message_thread_id", thread));
        }
        self.http
            .multipart("sendDocument", "document", name, None, bytes, &fields)
            .await?;
        Ok(())
    }
}

/// Reusable, short-budget transport for hosts that send individual typing requests.
pub struct BotTyping<'a>(crate::bot_http::SinglePosts<'a>);

impl BotTyping<'_> {
    /// `true` means Telegram throttled this heartbeat. No body read or retry.
    pub async fn send(&self, chat: &str, topic: Option<i64>) -> Result<bool, BotApiError> {
        let response = self.prepare(chat, topic)?.send().await?;
        Ok(response.status() == 429)
    }

    fn prepare(
        &self,
        chat: &str,
        topic: Option<i64>,
    ) -> Result<crate::bot_http::PreparedPost, BotApiError> {
        Ok(self.0.prepare(
            "sendChatAction",
            &json!({"chat_id":chat,"action":"typing","message_thread_id":topic}),
        )?)
    }
}

/// Reusable command-menu transport. The host owns scope, registration decisions,
/// comparison against the requested menu, and retries after a fresh read-back.
pub struct BotCommandMenu<'a>(crate::bot_http::SinglePosts<'a>);

impl BotCommandMenu<'_> {
    pub async fn get_commands(&self, query: &Value) -> Result<Value, BotApiError> {
        let commands = self.request("getMyCommands", query).await?;
        if !commands.is_array() {
            return Err(BotApiError::Malformed);
        }
        Ok(commands)
    }

    pub async fn set_commands(&self, body: &Value) -> Result<(), BotApiError> {
        if self.request("setMyCommands", body).await? != true {
            return Err(BotApiError::Unacknowledged);
        }
        Ok(())
    }

    async fn request(&self, endpoint: &str, body: &Value) -> Result<Value, BotApiError> {
        let response = self.0.prepare(endpoint, body)?.send().await?;
        let status = response.status();
        let envelope = response.json().await?;
        if !(200..300).contains(&status) || envelope["ok"] != true {
            return Err(BotApiError::Unacknowledged);
        }
        Ok(envelope["result"].clone())
    }
}

fn bot_api_reply(
    method: &str,
    endpoint: &str,
    reply: crate::bot_http::JsonResponse,
) -> Result<BotApiReply, BotApiError> {
    if !(200..300).contains(&reply.status) || reply.body["ok"] == false {
        return Err(BotApiError::Rejected {
            status: reply.status,
            rejection: classify_rejection(method, endpoint, reply.status, &reply.body),
        });
    }
    Ok(BotApiReply {
        acknowledged: reply.body["ok"] == true,
        result: reply.body["result"].clone(),
    })
}

fn updates_query(offset: Option<i64>, wait_seconds: u8, allowed_updates: &[&str]) -> Value {
    let mut body = json!({"timeout":wait_seconds,"allowed_updates":allowed_updates});
    if let Some(offset) = offset {
        body["offset"] = json!(offset);
    }
    body
}

fn classify_rejection(
    method: &str,
    endpoint: &str,
    status: u16,
    body: &Value,
) -> Option<ApiRejection> {
    if method != "POST"
        || status != 400
        || body["ok"] != false
        || body["error_code"].as_i64() != Some(400)
    {
        return None;
    }
    Some(match (endpoint, body["description"].as_str()?) {
        ("sendMessage", text) if text.starts_with("Bad Request: can't parse entities") => {
            ApiRejection::InvalidFormatting
        }
        ("sendMessage", REPLY_TARGET_MISSING) => ApiRejection::ReplyTargetMissing,
        ("editMessageText", "Bad Request: message to edit not found") => {
            ApiRejection::EditTargetMissing
        }
        ("editMessageText", "Bad Request: message can't be edited") => {
            ApiRejection::EditNotPermitted
        }
        ("editMessageText", "Bad Request: message is not modified")
        | (
            "editMessageText",
            "Bad Request: message is not modified: specified new message content and reply markup are exactly the same as a current content and reply markup of the message",
        ) => ApiRejection::Unchanged,
        ("deleteMessage", "Bad Request: message to delete not found") => {
            ApiRejection::DeleteTargetMissing
        }
        _ => return None,
    })
}

// Deserialize straight from the wire: duplicate envelope fields are invalid,
// and an explicit null result/error_code/parameters is not an absent field.
#[derive(serde::Deserialize)]
struct PreviewEnvelope {
    ok: bool,
    #[serde(default, deserialize_with = "present")]
    result: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    error_code: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    parameters: Option<Value>,
    description: Option<String>,
}

fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    serde::Deserialize::deserialize(deserializer).map(Some)
}

pub struct Telegram {
    client: Client,
    origin: String,
    token: String,
    bot_id: String,
}

/// Point-in-time Bot API evidence for a possible polling connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TelegramReadiness {
    /// The configured bot identity was verified and no webhook was installed.
    PollingReady,
    /// The configured bot identity was verified, but a webhook is installed.
    ActiveWebhook,
}

#[derive(Debug)]
pub struct Batch {
    pub messages: Vec<Message>,
    /// Persist this only after your app has safely handled this batch. When
    /// no events were returned, keep using the previous offset.
    pub next_offset: Option<i64>,
}

impl Telegram {
    /// Connect to Telegram's official HTTPS API. Does not send a request.
    pub fn new(token: impl Into<String>) -> Result<Self, Error> {
        let token = token.into();
        let (id, secret) = token.split_once(':').ok_or(Error::Configuration)?;
        if id.len() > 20
            || id.parse::<u64>().ok().filter(|id| *id > 0).is_none()
            || secret.is_empty()
            || secret.len() > 128
            || !secret
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return Err(Error::Configuration);
        }
        let bot_id = id.to_owned();
        Ok(Self {
            client: http::client(Duration::from_secs(45))?,
            origin: "https://api.telegram.org".into(),
            token,
            bot_id,
        })
    }

    fn url(&self, method: &str) -> String {
        format!("{}/bot{}/{}", self.origin, self.token, method)
    }

    /// Check the configured bot identity and whether a webhook prevents polling.
    ///
    /// Explicitly calls only `getMe` and, after verifying the bot identity,
    /// `getWebhookInfo`. Each request is limited to eight seconds and a
    /// 32 KiB response body, with ten seconds total for both requests.
    /// This never polls, changes the
    /// webhook, sends a message, or returns credentials or account details.
    /// A ready result does not reserve the poller: the host still owns
    /// exclusive polling, authorization and any connection handoff.
    pub async fn check_readiness(&self) -> Result<TelegramReadiness, Error> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let identity = self.readiness_request("getMe", deadline).await?;
        let id = identity["id"]
            .as_u64()
            .filter(|id| *id > 0)
            .ok_or(Error::Payload)?;
        if identity["is_bot"] != true {
            return Err(Error::Payload);
        }
        if self.bot_id.parse::<u64>() != Ok(id) {
            return Err(Error::Authentication);
        }
        let webhook = self.readiness_request("getWebhookInfo", deadline).await?;
        let url = webhook["url"].as_str().ok_or(Error::Payload)?;
        if url.is_empty() {
            Ok(TelegramReadiness::PollingReady)
        } else {
            Ok(TelegramReadiness::ActiveWebhook)
        }
    }

    async fn readiness_request(&self, method: &str, deadline: Instant) -> Result<Value, Error> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::Transport);
        }
        let mut response = http::json_with_limit(
            self.client
                .post(self.url(method))
                .timeout(remaining.min(Duration::from_secs(8)))
                .json(&json!({})),
            MAX_READINESS_RESPONSE,
        )
        .await?;
        if Instant::now() >= deadline {
            return Err(Error::Transport);
        }
        Ok(response["result"].take())
    }

    /// Long-poll for ordinary messages. Do not run multiple pollers for the
    /// same bot or combine polling with an active webhook.
    pub async fn poll(&self, offset: Option<i64>, wait_seconds: u8) -> Result<Batch, Error> {
        let payload = self
            .poll_updates(offset, wait_seconds, &["message"])
            .await?;
        let events = payload["result"].as_array().ok_or(Error::Payload)?;
        let mut batch = Batch {
            messages: vec![],
            next_offset: None,
        };
        for update in events {
            let update_id = update["update_id"]
                .as_i64()
                .filter(|id| *id >= 0)
                .ok_or(Error::Payload)?;
            let next = update_id.checked_add(1).ok_or(Error::Payload)?;
            batch.next_offset = Some(
                batch
                    .next_offset
                    .map_or(next, |previous| previous.max(next)),
            );
            if let Some(message) = self.message(update_id, &update["message"])? {
                batch.messages.push(message);
            }
        }
        Ok(batch)
    }

    async fn poll_updates(
        &self,
        offset: Option<i64>,
        wait_seconds: u8,
        allowed_updates: &[&str],
    ) -> Result<Value, Error> {
        if wait_seconds > 30 || offset.is_some_and(|offset| offset < 0) {
            return Err(Error::Configuration);
        }
        let body = updates_query(offset, wait_seconds, allowed_updates);
        http::json(self.client.post(self.url("getUpdates")).json(&body)).await
    }

    fn message(&self, update_id: i64, message: &Value) -> Result<Option<Message>, Error> {
        if message["from"]["is_bot"] != false
            || !message["sender_chat"].is_null()
            || !message["direct_messages_topic"].is_null()
            || message["is_automatic_forward"] == true
        {
            return Ok(None);
        }
        let attachment = TelegramAttachment::from_message(message);
        let (text, entities) =
            if let Some(text) = message["text"].as_str().filter(|s| !s.trim().is_empty()) {
                (text, &message["entities"])
            } else if let Some(caption) = attachment
                .as_ref()
                .and_then(|_| message["caption"].as_str())
            {
                (caption, &message["caption_entities"])
            } else {
                ("", &Value::Null)
            };
        if text.trim().is_empty() && attachment.is_none() {
            return Ok(None);
        }
        let chat = message["chat"]["id"]
            .as_i64()
            .filter(|id| *id != 0)
            .ok_or(Error::Payload)?;
        let msg = message["message_id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or(Error::Payload)?;
        let sender = message["from"]["id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or(Error::Payload)?;
        let topic = if message["is_topic_message"] == true {
            Some(
                message["message_thread_id"]
                    .as_i64()
                    .filter(|id| *id > 0)
                    .ok_or(Error::Payload)?,
            )
        } else {
            None
        };
        Ok(Some(Message {
            provider: Provider::Telegram,
            event_id: update_id.to_string(),
            sender_id: sender.to_string(),
            conversation_id: chat.to_string(),
            thread_id: topic.map(|id| id.to_string()),
            text: text.into(),
            destination: Box::new(Destination::Telegram {
                bot: self.bot_id.clone(),
                chat,
                message: msg,
                topic,
                attachment,
                // If a malformed payload supplies a blank text field alongside
                // a nonblank caption, retain the historical raw caption but
                // do not treat it as an address (Messaging selects text first).
                mentions: if message["text"].as_str().is_some_and(|value| value != text) {
                    MentionMetadata::Unavailable
                } else {
                    MentionMetadata::from_entities(text, entities)
                },
            }),
        }))
    }
}

impl crate::Typing for Telegram {
    async fn typing(&self, to: &Message) -> Result<crate::TypingOutcome, Error> {
        let (chat, topic) = match to.destination.as_ref() {
            Destination::Telegram {
                bot, chat, topic, ..
            } if bot == &self.bot_id => (chat, topic),
            _ => return Err(Error::WrongDestination),
        };
        let mut body = json!({"chat_id": chat, "action": "typing"});
        if let Some(topic) = topic {
            body["message_thread_id"] = json!(topic);
        }
        let result = http::json(self.client.post(self.url("sendChatAction")).json(&body)).await?;
        if result["result"] != true {
            return Err(Error::ProviderRejected);
        }
        Ok(crate::TypingOutcome::Sent)
    }
}

impl Reply for Telegram {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        let (chat, message, topic) = self.reply_destination(to)?;
        self.send_reply(chat, message, topic, text, false).await
    }

    #[cfg(feature = "formatting")]
    async fn reply_formatted(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        let (chat, message, topic) = self.reply_destination(to)?;
        if text.provider() != Provider::Telegram {
            return Err(Error::WrongDestination);
        }
        check_text(text.plain(), 4096)?;
        self.send_reply(chat, message, topic, text.body(), true)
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
        let (chat, incoming_id, _) = self.reply_destination(to)?;
        if text.provider() != Provider::Telegram {
            return Err(Error::WrongDestination);
        }
        let message_id = posted
            .message_id()
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && *id != incoming_id)
            .ok_or(Error::Payload)?;
        check_text(text.plain(), 4096)?;
        check_text(text.body(), 32_768)?;
        let body = json!({
            "chat_id": chat,
            "message_id": message_id,
            "text": text.body(),
            "parse_mode": "HTML",
            "link_preview_options": {"is_disabled": true}
        });
        // The chat and message ID point to the existing forum message; the
        // edit API does not take a thread ID or change reply relationships.
        let value = http::json(self.client.post(self.url("editMessageText")).json(&body)).await?;
        if value["result"]["message_id"].as_i64() != Some(message_id)
            || value["result"]["chat"]["id"].as_i64() != Some(chat)
        {
            return Err(Error::Payload);
        }
        Ok(())
    }
}

impl Telegram {
    fn reply_destination(&self, to: &Message) -> Result<(i64, i64, Option<i64>), Error> {
        match to.destination.as_ref() {
            Destination::Telegram {
                bot,
                chat,
                message,
                topic,
                ..
            } if bot == &self.bot_id => Ok((*chat, *message, *topic)),
            _ => Err(Error::WrongDestination),
        }
    }

    async fn send_reply(
        &self,
        chat: i64,
        message: i64,
        topic: Option<i64>,
        text: &str,
        html: bool,
    ) -> Result<Receipt, Error> {
        // Telegram counts characters after entity parsing, so allow bounded
        // markup expansion after the plain version has been checked.
        check_text(text, if html { 32_768 } else { 4096 })?;
        let mut body = json!({
            "chat_id":chat, "text":text,
            "reply_parameters":{"message_id":message,"allow_sending_without_reply":false},
            "link_preview_options":{"is_disabled":true}
        });
        if let Some(topic) = topic {
            body["message_thread_id"] = json!(topic);
        }
        if html {
            body["parse_mode"] = json!("HTML");
        }
        let value = http::json(self.client.post(self.url("sendMessage")).json(&body)).await?;
        let id = value["result"]["message_id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or(Error::Payload)?;
        Ok(Receipt {
            message_id: id.to_string(),
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/telegram.rs"]
mod tests;
