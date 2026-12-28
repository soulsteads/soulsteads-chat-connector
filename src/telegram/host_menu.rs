//! Telegram inline keyboards for host-owned approvals and model choices.
use super::{ApprovalPreview, BotApi, BotApiError, BotApiReply, BotMessageContext, BotOperation};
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
