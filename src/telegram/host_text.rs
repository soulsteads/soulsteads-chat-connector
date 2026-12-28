//! Telegram message wire shape for hosts that own rendering and delivery policy.
use super::{BotApi, BotApiError, BotApiReply, BotOperation};
use serde_json::{Value, json};

#[derive(Clone, PartialEq, Eq)]
pub struct BotTextEntity {
    pub kind: &'static str,
    /// UTF-8 byte offsets into the host's prepared text.
    pub start: usize,
    pub end: usize,
    pub url: Option<String>,
    pub language: Option<String>,
}

#[derive(Clone, Copy)]
pub enum BotTextFormat<'a> {
    Plain,
    Html,
    Entities(&'a [BotTextEntity]),
}

#[derive(Clone, Copy)]
pub struct BotText<'a> {
    pub chat: &'a str,
    pub text: &'a str,
    pub topic: Option<i64>,
    /// Legacy reply target. The host decides whether to retry without it.
    pub reply_to: Option<i64>,
    pub disable_link_preview: bool,
    pub format: BotTextFormat<'a>,
}

fn apply_format(
    body: &mut Value,
    text: &str,
    format: BotTextFormat<'_>,
) -> Result<(), BotApiError> {
    match format {
        BotTextFormat::Plain => {}
        BotTextFormat::Html => body["parse_mode"] = json!("HTML"),
        BotTextFormat::Entities(entities) if !entities.is_empty() => {
            let mut serialized = Vec::with_capacity(entities.len());
            for entity in entities {
                let span = text
                    .get(entity.start..entity.end)
                    .filter(|span| !span.is_empty())
                    .ok_or(BotApiError::InvalidTextEntity)?;
                let offset = text[..entity.start].encode_utf16().count();
                let length = span.encode_utf16().count();
                let mut value = json!({"type":entity.kind,"offset":offset,"length":length});
                if let Some(url) = &entity.url {
                    value["url"] = json!(url);
                }
                if let Some(language) = &entity.language
                    && !language.is_empty()
                {
                    value["language"] = json!(language);
                }
                serialized.push(value);
            }
            body["entities"] = Value::Array(serialized);
        }
        BotTextFormat::Entities(_) => {}
    }
    Ok(())
}

impl BotApi<'_> {
    pub async fn send_text(&self, message: BotText<'_>) -> Result<BotApiReply, BotApiError> {
        let mut body = json!({"chat_id":message.chat,"text":message.text});
        if message.disable_link_preview {
            body["link_preview_options"] = json!({"is_disabled":true});
        }
        if let Some(topic) = message.topic {
            body["message_thread_id"] = json!(topic);
        }
        if let Some(parent) = message.reply_to {
            body["reply_to_message_id"] = json!(parent);
        }
        apply_format(&mut body, message.text, message.format)?;
        self.call(BotOperation::SendMessage, body).await
    }

    pub async fn edit_text(
        &self,
        chat: &str,
        message: i64,
        text: &str,
        format: BotTextFormat<'_>,
    ) -> Result<BotApiReply, BotApiError> {
        let mut body = json!({"chat_id":chat,"message_id":message,"text":text});
        apply_format(&mut body, text, format)?;
        self.call(BotOperation::EditMessage, body).await
    }

    pub async fn delete_message(
        &self,
        chat: &str,
        message: i64,
    ) -> Result<BotApiReply, BotApiError> {
        self.call(
            BotOperation::DeleteMessage,
            json!({"chat_id":chat,"message_id":message}),
        )
        .await
    }
}
