//! Telegram inline keyboards for host-owned approvals and model choices.
use super::{
    ApprovalPreview, BotApi, BotApiError, BotApiReply, BotCallback, BotMessageContext,
    BotOperation, BotScalar,
};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub struct BotInlineButton<'a> {
    pub label: &'a str,
    pub callback: &'a str,
}

#[derive(Clone, Copy)]
pub struct BotMenuReply {
    pub id: i64,
    pub allow_missing: bool,
}

#[derive(Clone, Copy)]
pub struct BotMenu<'a> {
    pub chat: i64,
    pub topic: Option<i64>,
    pub text: &'a str,
    pub reply_to: Option<BotMenuReply>,
    pub keyboard: Option<&'a [Vec<BotInlineButton<'a>>]>,
    pub disable_link_preview: bool,
}

/// Wire evidence only. An acknowledged result need not match a host's
/// intended destination or carry a usable message ID.
pub struct BotMessageReceipt {
    pub acknowledged: bool,
    pub message: BotMessageContext,
    text: Option<String>,
    // Retain exact equality, including unexpected fields and malformed markup.
    markup: Value,
}

impl BotMessageReceipt {
    fn decode(mut result: Value, acknowledged: bool) -> Self {
        Self {
            acknowledged,
            message: BotMessageContext::decode(&result),
            text: result["text"].as_str().map(str::to_owned),
            markup: result
                .get_mut("reply_markup")
                .map(Value::take)
                .unwrap_or(Value::Null),
        }
    }
}

/// A Telegram chat and optional forum topic proven by the provider message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BotMenuChat {
    pub id: i64,
    pub topic: Option<i64>,
    pub private: bool,
}

/// A verified wire identity for a bot-authored menu message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BotMenuMessage {
    pub chat: BotMenuChat,
    pub id: i64,
}

fn positive_id(value: Option<&BotScalar>) -> Option<i64> {
    value?.as_i64().filter(|id| *id > 0)
}

impl BotMenuMessage {
    pub fn from_bot(message: &BotMessageContext, bot: &str) -> Option<Self> {
        if message.sender.is_bot != Some(true)
            || positive_id(message.sender.id.as_ref())?.to_string() != bot
        {
            return None;
        }
        let id = message.chat_id.as_ref()?.as_i64()?;
        let private = match message.chat_type.as_deref()? {
            "private" if id > 0 => true,
            "group" | "supergroup" if id < 0 => false,
            _ => return None,
        };
        let topic = match (message.thread_id_present, message.is_topic_message) {
            (false, false) => None,
            (true, true) => Some(positive_id(message.thread_id.as_ref())?),
            _ => return None,
        };
        Some(Self {
            chat: BotMenuChat { id, topic, private },
            id: positive_id(message.message_id.as_ref())?,
        })
    }
}

impl BotMessageReceipt {
    pub fn bot_menu_message(&self, bot: &str) -> Option<BotMenuMessage> {
        self.acknowledged
            .then(|| BotMenuMessage::from_bot(&self.message, bot))
            .flatten()
    }
}

/// A wire callback from the bot's accessible keyboard. Hosts still bind the
/// choice data, actor, exact destination and message to their pending menu.
pub struct BotMenuChoice<'a> {
    pub menu: BotMenuMessage,
    pub actor: i64,
    pub data: &'a str,
}

impl BotCallback {
    pub fn menu_callback_id(&self) -> Option<&str> {
        self.id.as_deref().filter(|id| {
            !id.is_empty() && id.len() <= 256 && id.bytes().all(|byte| byte.is_ascii_graphic())
        })
    }

    pub fn inline_menu_choice(&self, bot: &str) -> Option<BotMenuChoice<'_>> {
        self.menu_callback_id()?;
        let data = self
            .data
            .as_deref()
            .filter(|data| !data.is_empty() && data.len() <= 64)?;
        let message = self.message.as_ref()?;
        message.date.filter(|date| *date > 0)?;
        if self.sender.is_bot != Some(false) {
            return None;
        }
        let menu = BotMenuMessage::from_bot(message, bot)?;
        let actor = positive_id(self.sender.id.as_ref())?;
        if menu.chat.private && actor != menu.chat.id {
            return None;
        }
        Some(BotMenuChoice { menu, actor, data })
    }
}

impl BotApiReply {
    pub fn message_receipt(self) -> BotMessageReceipt {
        BotMessageReceipt::decode(self.result, self.acknowledged)
    }
}

pub enum BotMenuPreview {
    Sent(Box<BotMessageReceipt>),
    MissingParent,
}

impl BotMenu<'_> {
    fn markup(self) -> Option<Value> {
        self.keyboard.map(|rows| {
            json!({"inline_keyboard": rows.iter().map(|row| row.iter().map(|button| {
                json!({"text":button.label,"callback_data":button.callback})
            }).collect::<Vec<_>>()).collect::<Vec<_>>()})
        })
    }

    /// Checks the provider echo only. The host must separately verify bot,
    /// chat, topic, and message identity before arming a choice.
    pub fn matches_content(self, message: &Value) -> bool {
        message["text"] == self.text
            && message["reply_markup"] == self.markup().unwrap_or(Value::Null)
    }

    /// Exact text and keyboard echo; the host still verifies scope and identity.
    pub fn matches_receipt(self, receipt: &BotMessageReceipt) -> bool {
        receipt.text.as_deref() == Some(self.text)
            && receipt.markup == self.markup().unwrap_or(Value::Null)
    }

    fn body(self) -> Value {
        let mut body = json!({"chat_id":self.chat,"text":self.text});
        if let Some(topic) = self.topic {
            body["message_thread_id"] = json!(topic);
        }
        if let Some(BotMenuReply { id, allow_missing }) = self.reply_to {
            body["reply_parameters"] =
                json!({"message_id":id,"allow_sending_without_reply":allow_missing});
        }
        if let Some(markup) = self.markup() {
            body["reply_markup"] = markup;
        }
        if self.disable_link_preview {
            body["link_preview_options"] = json!({"is_disabled":true});
        }
        body
    }
}

impl BotApi<'_> {
    pub async fn send_menu(&self, menu: BotMenu<'_>) -> Result<BotApiReply, BotApiError> {
        self.call(BotOperation::SendMessage, menu.body()).await
    }

    pub async fn send_menu_preview(
        &self,
        menu: BotMenu<'_>,
    ) -> Result<ApprovalPreview, BotApiError> {
        self.send_approval_preview(&menu.body()).await
    }

    pub async fn send_menu_preview_receipt(
        &self,
        menu: BotMenu<'_>,
    ) -> Result<BotMenuPreview, BotApiError> {
        Ok(match self.send_menu_preview(menu).await? {
            ApprovalPreview::Sent(value) => {
                BotMenuPreview::Sent(Box::new(BotMessageReceipt::decode(value, true)))
            }
            ApprovalPreview::MissingParent => BotMenuPreview::MissingParent,
        })
    }

    pub async fn answer_callback(
        &self,
        id: &str,
        text: Option<&str>,
    ) -> Result<BotApiReply, BotApiError> {
        let mut body = json!({"callback_query_id":id});
        if let Some(text) = text {
            body["text"] = json!(text);
        }
        self.call(BotOperation::AnswerCallback, body).await
    }

    pub async fn edit_menu_text(
        &self,
        chat: i64,
        message: i64,
        text: &str,
    ) -> Result<BotApiReply, BotApiError> {
        self.call(BotOperation::EditMessage, json!({"chat_id":chat,"message_id":message,"text":text,"reply_markup":{"inline_keyboard":[]}})).await
    }

    pub async fn clear_menu(&self, chat: i64, message: i64) -> Result<BotApiReply, BotApiError> {
        self.call(
            BotOperation::EditReplyMarkup,
            json!({"chat_id":chat,"message_id":message,"reply_markup":{"inline_keyboard":[]}}),
        )
        .await
    }
}
