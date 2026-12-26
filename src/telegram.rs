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
mod media;
mod reactions;
pub(crate) use address::MentionMetadata;
pub use address::TelegramAddress;
pub use choices::{
    TelegramChoice, TelegramChoiceCallback, TelegramInteractiveBatch, TelegramInteractiveEvent,
    TelegramPendingMenu,
};
pub use commands::TelegramCommandScope;
pub(crate) use media::TelegramAttachment;
pub use reactions::{
    TelegramApprovalBatch, TelegramApprovalDecision, TelegramApprovalEvent,
    TelegramApprovalReaction, TelegramPendingReactionApproval,
};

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
        let mut body = json!({"timeout":wait_seconds,"allowed_updates":allowed_updates});
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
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
