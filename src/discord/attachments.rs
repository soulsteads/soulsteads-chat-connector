use super::{Discord, id};
use crate::{
    Attachment, AttachmentChat, AttachmentFuture, AttachmentInfo, Destination, Error,
    MAX_ATTACHMENT_BYTES, Message, Receipt, check_text, http,
};
use reqwest::{Url, header, multipart};
use serde_json::{Value, json};

/// A Discord Gateway attachment, not an arbitrary download destination.
#[derive(Clone)]
pub(crate) struct DiscordAttachment {
    info: AttachmentInfo,
    url: Url,
}

impl std::fmt::Debug for DiscordAttachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscordAttachment")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl DiscordAttachment {
    pub(super) fn parse(value: &Value) -> Option<Self> {
        let filename = value["filename"].as_str()?;
        let size = usize::try_from(value["size"].as_u64()?).ok()?;
        if !crate::attachment::valid_filename(filename) || size > MAX_ATTACHMENT_BYTES {
            return None;
        }
        let url = Url::parse(value["url"].as_str()?).ok()?;
        if url.scheme() != "https"
            || !matches!(
                url.host_str(),
                Some("cdn.discordapp.com" | "media.discordapp.net")
            )
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || !url.path().starts_with("/attachments/")
        {
            return None;
        }
        Some(Self {
            info: AttachmentInfo {
                filename: filename.into(),
                size,
            },
            url,
        })
    }

    pub(crate) fn info(&self) -> AttachmentInfo {
        self.info.clone()
    }

    async fn download(&self, client: &reqwest::Client) -> Result<Attachment, Error> {
        // The client never follows redirects or supplies default authorization.
        let mut response = http::checked(client.get(self.url.clone())).await?;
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
        if bytes.len() != self.info.size {
            return Err(Error::Payload);
        }
        Attachment::new(self.info.filename.clone(), bytes)
    }
}

impl AttachmentChat for Discord {
    fn receive_attachment<'a>(
        &'a self,
        message: &'a Message,
    ) -> AttachmentFuture<'a, Option<Attachment>> {
        Box::pin(async move {
            match message.destination.as_ref() {
                Destination::Discord {
                    bot, attachment, ..
                } if bot == &self.bot_id => match attachment {
                    Some(file) => file.download(&self.client).await.map(Some),
                    None => Ok(None),
                },
                _ => Err(Error::WrongDestination),
            }
        })
    }

    fn reply_with_attachment<'a>(
        &'a self,
        to: &'a Message,
        text: &'a str,
        attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(async move {
            let (channel, message) = match to.destination.as_ref() {
                Destination::Discord {
                    bot,
                    channel,
                    message,
                    ..
                } if bot == &self.bot_id => (channel, message),
                _ => return Err(Error::WrongDestination),
            };
            if !text.is_empty() {
                check_text(text, 2000)?;
            }
            let mut payload = json!({
                "flags": 4,
                "allowed_mentions": {"parse": [], "replied_user": false},
                "message_reference": {"message_id": message, "channel_id": channel, "fail_if_not_exists": true},
                "attachments": [{"id": 0, "filename": attachment.filename()}]
            });
            if !text.is_empty() {
                payload["content"] = json!(text);
            }
            let file = multipart::Part::bytes(attachment.bytes().to_vec())
                .file_name(attachment.filename().to_owned())
                .mime_str(attachment.content_type())
                .map_err(|_| Error::Payload)?;
            let form = multipart::Form::new()
                .text("payload_json", payload.to_string())
                .part("files[0]", file);
            let mut authorization = header::HeaderValue::from_str(&format!("Bot {}", self.token))
                .map_err(|_| Error::Configuration)?;
            authorization.set_sensitive(true);
            let result = http::body_json(
                self.client
                    .post(format!("{}/channels/{channel}/messages", self.api))
                    .header(header::AUTHORIZATION, authorization)
                    .multipart(form),
            )
            .await?;
            let message_id = id(&result["id"]).ok_or(Error::Payload)?;
            if id(&result["channel_id"]) != Some(channel.as_str()) {
                return Err(Error::Payload);
            }
            Ok(Receipt {
                message_id: message_id.into(),
            })
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/discord/attachments.rs"]
mod tests;
