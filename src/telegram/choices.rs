//! Native inline choice menus for Telegram bot prompts.
use super::{Telegram, TelegramApprovalReaction};
use crate::{
    ChatContext, Error, Message, Provider,
    access::{AccessPolicy, Interaction},
    check_text, http,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, time::Duration};

const PREFIX: &str = "sc1:";
const MAX_CHOICES: usize = 10;
const MAX_ID_BYTES: usize = 48;
const MAX_LABEL_UNITS: usize = 64;

/// One predefined command choice. Supply an opaque ID, not arguments,
/// secrets, or an encoded action; callback data is visible to clients.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TelegramChoice<'a> {
    pub id: &'a str,
    pub label: &'a str,
}

/// An event from the authenticated Telegram poll.
#[non_exhaustive]
pub enum TelegramInteractiveEvent {
    Message(Message),
    Choice(TelegramChoiceCallback),
    Reaction(TelegramApprovalReaction),
}

/// Updates from one authenticated Telegram poll, in the provider's response
/// order across messages, choices, and reactions.
pub struct TelegramInteractiveBatch {
    pub events: Vec<TelegramInteractiveEvent>,
    /// Persist only after processing the ordered events safely. If absent,
    /// keep using the previous offset.
    pub next_offset: Option<i64>,
}

/// An inline keyboard callback received through this connector's poll.
pub struct TelegramChoiceCallback {
    bot: String,
    chat: i64,
    topic: Option<i64>,
    prompt: i64,
    actor: i64,
    update_id: i64,
    callback_id: String,
    choice: String,
}

impl TelegramChoiceCallback {
    /// Index pending menus by bot installation, chat, and prompt message.
    pub fn source(&self) -> (i64, i64) {
        (self.chat, self.prompt)
    }

    pub fn update_id(&self) -> i64 {
        self.update_id
    }
}

/// A sent menu with the exact provider-issued message ID and its authorized
/// actor. Keep the handle with the action state. If it is lost after restart,
/// fail closed. This type does not perform an action or enforce one use.
pub struct TelegramPendingMenu {
    bot: String,
    chat: i64,
    topic: Option<i64>,
    prompt: i64,
    actor: i64,
    choices: Vec<String>,
}

impl TelegramPendingMenu {
    pub fn source(&self) -> (i64, i64) {
        (self.chat, self.prompt)
    }

    /// Check the original installation, chat, topic, prompt, actor and choice
    /// against the current command grant. After matching, the host must check
    /// expiry and atomically consume the menu before execution.
    pub fn admit(
        &self,
        callback: &TelegramChoiceCallback,
        policy: &AccessPolicy<'_>,
    ) -> Result<&str, Error> {
        let topic = self.topic.map(|id| id.to_string());
        let context = topic
            .as_deref()
            .map_or(ChatContext::Main, ChatContext::Thread);
        if callback.bot != self.bot
            || callback.source() != self.source()
            || callback.topic != self.topic
            || callback.actor != self.actor
            || !policy.matches(
                Provider::Telegram,
                &self.chat.to_string(),
                context,
                &self.actor.to_string(),
                Interaction::Command,
            )
        {
            return Err(Error::WrongDestination);
        }
        self.choices
            .iter()
            .find(|id| **id == callback.choice)
            .map(String::as_str)
            .ok_or(Error::WrongDestination)
    }
}

impl Telegram {
    /// Send ordinary text with one inline button per row in the source chat
    /// and exact topic. The command grant must already authorize the sender.
    /// Delivery with no exact provider receipt produces no pending menu.
    pub async fn post_choice_menu(
        &self,
        to: &Message,
        text: &str,
        choices: &[TelegramChoice<'_>],
        policy: &AccessPolicy<'_>,
    ) -> Result<TelegramPendingMenu, Error> {
        let (chat, incoming, topic) = self.reply_destination(to)?;
        if !policy.allows(to, Interaction::Command) {
            return Err(Error::WrongDestination);
        }
        let actor = to
            .sender_id()
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or(Error::WrongDestination)?;
        check_text(text, 4096)?;
        if choices.is_empty() || choices.len() > MAX_CHOICES {
            return Err(Error::Configuration);
        }
        let mut ids = BTreeSet::new();
        let mut rows = Vec::new();
        for choice in choices {
            if !valid_choice(choice.id)
                || !ids.insert(choice.id)
                || choice.label.trim().is_empty()
                || choice.label.chars().any(char::is_control)
                || choice
                    .label
                    .encode_utf16()
                    .take(MAX_LABEL_UNITS + 1)
                    .count()
                    > MAX_LABEL_UNITS
            {
                return Err(Error::Configuration);
            }
            rows.push(
                json!([{"text":choice.label,"callback_data":format!("{PREFIX}{}", choice.id)}]),
            );
        }
        let mut body = json!({
            "chat_id": chat, "text": text,
            "reply_parameters": {"message_id": incoming, "allow_sending_without_reply": false},
            "link_preview_options": {"is_disabled": true},
            "reply_markup": {"inline_keyboard": rows}
        });
        if let Some(topic) = topic {
            body["message_thread_id"] = json!(topic);
        }
        let value = http::json(self.client.post(self.url("sendMessage")).json(&body)).await?;
        let result = &value["result"];
        let prompt = result["message_id"]
            .as_i64()
            .filter(|id| *id > 0 && *id != incoming)
            .ok_or(Error::Payload)?;
        if result["chat"]["id"].as_i64() != Some(chat) || message_topic(result) != Some(topic) {
            return Err(Error::Payload);
        }
        Ok(TelegramPendingMenu {
            bot: self.bot_id.clone(),
            chat,
            topic,
            prompt,
            actor,
            choices: choices.iter().map(|choice| choice.id.to_owned()).collect(),
        })
    }

    /// Dismiss Telegram's waiting indicator. Hosts should acknowledge
    /// promptly, including denied choices, without exposing denial details.
    /// This call never admits, claims, or executes a selection.
    pub async fn acknowledge_choice(&self, callback: &TelegramChoiceCallback) -> Result<(), Error> {
        if callback.bot != self.bot_id {
            return Err(Error::WrongDestination);
        }
        let body = json!({"callback_query_id": callback.callback_id});
        let value = http::json(
            self.client
                .post(self.url("answerCallbackQuery"))
                .timeout(Duration::from_secs(5))
                .json(&body),
        )
        .await?;
        if value["result"] != true {
            return Err(Error::ProviderRejected);
        }
        Ok(())
    }
}

fn valid_choice(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn message_topic(message: &Value) -> Option<Option<i64>> {
    match message["is_topic_message"].as_bool() {
        Some(true) => message["message_thread_id"]
            .as_i64()
            .filter(|id| *id > 0)
            .map(Some),
        Some(false) => Some(None),
        None if message["is_topic_message"].is_null() => Some(None),
        None => None,
    }
}

pub(super) fn parse_callback(bot: &str, id: i64, value: &Value) -> Option<TelegramChoiceCallback> {
    let message = &value["message"];
    // Inaccessible messages have date=0. Inline-mode callbacks have no
    // scoped bot-issued chat message. Reject both rather than infer a route.
    if !value["inline_message_id"].is_null()
        || !value["game_short_name"].is_null()
        || message["date"].as_i64()? <= 0
        || message["from"]["is_bot"] != true
        || message["from"]["id"].as_u64()?.to_string() != bot
        || value["from"]["is_bot"] != false
        || !message["sender_chat"].is_null()
        || !message["direct_messages_topic"].is_null()
        || message["is_automatic_forward"] == true
    {
        return None;
    }
    let choice = value["data"]
        .as_str()?
        .strip_prefix(PREFIX)
        .filter(|id| valid_choice(id))?;
    let callback_id = value["id"].as_str().filter(|id| {
        !id.is_empty() && id.len() <= 128 && id.bytes().all(|byte| byte.is_ascii_graphic())
    })?;
    Some(TelegramChoiceCallback {
        bot: bot.to_owned(),
        chat: message["chat"]["id"].as_i64().filter(|id| *id != 0)?,
        topic: message_topic(message)?,
        prompt: message["message_id"].as_i64().filter(|id| *id > 0)?,
        actor: value["from"]["id"].as_i64().filter(|id| *id > 0)?,
        update_id: id,
        callback_id: callback_id.to_owned(),
        choice: choice.to_owned(),
    })
}

#[cfg(test)]
#[path = "../../tests/unit/telegram/choices.rs"]
mod tests;
