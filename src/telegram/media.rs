//! Native Telegram documents and photo intake. Sending a document preserves original image bytes.
use super::Telegram;
use crate::{
    Attachment, AttachmentChat, AttachmentFuture, AttachmentInfo, Destination, Error,
    MAX_ATTACHMENT_BYTES, Message, Provider, Receipt, attachment::valid_filename, check_text,
    format, http,
};
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub(crate) struct TelegramAttachment {
    id: String,
    filename: String,
    size: usize,
    photo: bool,
}

impl TelegramAttachment {
    pub(crate) fn info(&self) -> AttachmentInfo {
        AttachmentInfo {
            filename: self.filename.clone(),
            size: self.size,
        }
    }

    pub(super) fn from_message(message: &Value) -> Option<Self> {
        Self::from_media(&message["document"], "attachment.bin", true).or_else(|| {
            message["photo"]
                .as_array()?
                .iter()
                .filter_map(|photo| {
                    let item = Self::from_media(photo, "photo.jpg", false)?;
                    let area = photo["width"]
                        .as_u64()?
                        .saturating_mul(photo["height"].as_u64()?);
                    Some((item.size <= MAX_ATTACHMENT_BYTES, area, item))
                })
                .max_by_key(|(eligible, area, _)| (*eligible, *area))
                .map(|(_, _, item)| item)
        })
    }

    fn from_media(media: &Value, fallback: &str, use_filename: bool) -> Option<Self> {
        let id = media["file_id"].as_str().filter(|id| {
            !id.is_empty() && id.len() <= 512 && id.bytes().all(|b| b.is_ascii_graphic())
        })?;
        let filename = if use_filename {
            media["file_name"]
                .as_str()
                .filter(|name| valid_filename(name))
                .unwrap_or(fallback)
        } else {
            fallback
        };
        Some(Self {
            id: id.into(),
            filename: filename.into(),
            size: file_size(media).unwrap_or(0),
            photo: !use_filename,
        })
    }
}

fn file_size(value: &Value) -> Option<usize> {
    value["file_size"]
        .as_u64()
        .map(|size| usize::try_from(size).unwrap_or(usize::MAX))
}

// The production origin is fixed by Telegram::new; only accept a relative
// provider path with ordinary segments, never use a URL supplied in a message.
fn valid_file_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_' | b'.'))
        })
}

impl AttachmentChat for Telegram {
    fn receive_attachment<'a>(
        &'a self,
        message: &'a Message,
    ) -> AttachmentFuture<'a, Option<Attachment>> {
        Box::pin(async move {
            self.reply_destination(message)?;
            let Destination::Telegram {
                attachment: Some(item),
                ..
            } = message.destination.as_ref()
            else {
                return Ok(None);
            };
            if item.size > MAX_ATTACHMENT_BYTES {
                return Err(Error::AttachmentLimit);
            }
            let file = http::json(
                self.client
                    .post(self.url("getFile"))
                    .json(&json!({"file_id":item.id})),
            )
            .await?;
            if file_size(&file["result"]).is_some_and(|size| size > MAX_ATTACHMENT_BYTES) {
                return Err(Error::AttachmentLimit);
            }
            let path = file["result"]["file_path"]
                .as_str()
                .filter(|path| valid_file_path(path))
                .ok_or(Error::Payload)?;
            let mut response = http::checked(
                self.client
                    .get(format!("{}/file/bot{}/{}", self.origin, self.token, path)),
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
            let filename = if item.photo {
                match path.rsplit_once('.').map(|(_, suffix)| suffix) {
                    Some("png") => "photo.png",
                    Some("gif") => "photo.gif",
                    Some("webp") => "photo.webp",
                    _ => &item.filename,
                }
            } else {
                &item.filename
            };
            Attachment::new(filename.to_owned(), bytes).map(Some)
        })
    }

    fn reply_with_attachment<'a>(
        &'a self,
        to: &'a Message,
        text: &'a str,
        attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(async move {
            let (chat, message, topic) = self.reply_destination(to)?;
            let part = Part::bytes(attachment.bytes().to_vec())
                .file_name(attachment.filename().to_owned())
                .mime_str(
                    attachment
                        .image_mime()
                        .unwrap_or("application/octet-stream"),
                )
                .map_err(|_| Error::Payload)?;
            let mut form = Form::new()
                .text("chat_id", chat.to_string())
                .text(
                    "reply_parameters",
                    json!({"message_id":message,"allow_sending_without_reply":false}).to_string(),
                )
                .part("document", part);
            if let Some(topic) = topic {
                form = form.text("message_thread_id", topic.to_string());
            }
            if !text.trim().is_empty() {
                let caption = format::render(Provider::Telegram, text);
                check_text(caption.plain(), 1024)?;
                check_text(caption.body(), 8192)?;
                form = form
                    .text("caption", caption.body().to_owned())
                    .text("parse_mode", "HTML");
            }
            let value =
                http::json(self.client.post(self.url("sendDocument")).multipart(form)).await?;
            let sent = &value["result"];
            if sent["chat"]["id"].as_i64() != Some(chat) {
                return Err(Error::Payload);
            }
            let id = sent["message_id"]
                .as_i64()
                .filter(|id| *id > 0)
                .ok_or(Error::Payload)?;
            Ok(Receipt {
                message_id: id.to_string(),
            })
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/telegram/media.rs"]
mod tests;
