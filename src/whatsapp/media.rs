//! WhatsApp Business Cloud API image and document delivery.
use super::{WhatsApp, numeric_id};
use crate::{
    Attachment, AttachmentChat, AttachmentFuture, AttachmentInfo, Error, MAX_ATTACHMENT_BYTES,
    Message, Receipt, check_text, http,
};
use reqwest::{
    Url,
    header::AUTHORIZATION,
    multipart::{Form, Part},
};
use serde_json::{Value, json};

const CAPTION_LIMIT: usize = 1024;

#[derive(Clone, Debug)]
pub(crate) struct WhatsAppAttachment {
    id: String,
    name: String,
}

impl WhatsAppAttachment {
    pub(crate) fn info(&self) -> AttachmentInfo {
        AttachmentInfo {
            filename: self.name.clone(),
            // Meta's webhook reports the media ID, not its byte length.
            size: 0,
        }
    }
}

pub(super) fn parse(item: &Value) -> Option<(&str, Option<WhatsAppAttachment>)> {
    let kind = item["type"].as_str()?;
    if kind == "text" {
        let text = item["text"]["body"].as_str()?;
        return check_text(text, 4096).ok().map(|()| (text, None));
    }
    if !matches!(kind, "image" | "document") {
        return None;
    }
    let media = &item[kind];
    let id = media["id"].as_str().filter(|id| numeric_id(id))?;
    let fallback = if kind == "image" {
        match media["mime_type"].as_str() {
            Some("image/jpeg") => "image.jpg",
            Some("image/png") => "image.png",
            _ => "image",
        }
    } else {
        "document"
    };
    let name = media["filename"]
        .as_str()
        .filter(|name| {
            !name.trim().is_empty()
                && *name != "."
                && *name != ".."
                && name.len() <= 120
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control)
        })
        .unwrap_or(fallback);
    let caption = media["caption"]
        .as_str()
        .filter(|caption| check_text(caption, CAPTION_LIMIT).is_ok())
        .unwrap_or("");
    Some((
        caption,
        Some(WhatsAppAttachment {
            id: id.into(),
            name: name.into(),
        }),
    ))
}

fn trusted_download(url: &Url) -> bool {
    url.scheme() == "https"
        && matches!(
            url.host_str(),
            Some("lookaside.fbsbx.com" | "graph.facebook.com")
        )
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

fn the_upload_type(attachment: &Attachment) -> Result<(&'static str, &'static str), Error> {
    if let Some(mime) = attachment.image_mime() {
        return match mime {
            "image/jpeg" | "image/png" => Ok(("image", mime)),
            _ => Err(Error::Unsupported),
        };
    }
    let mime = attachment.content_type();
    match mime {
        "text/plain"
        | "application/pdf"
        | "application/msword"
        | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        | "application/vnd.ms-excel"
        | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        | "application/vnd.ms-powerpoint"
        | "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
            Ok(("document", mime))
        }
        _ => Err(Error::Unsupported),
    }
}

impl AttachmentChat for WhatsApp {
    fn receive_attachment<'a>(
        &'a self,
        message: &'a Message,
    ) -> AttachmentFuture<'a, Option<Attachment>> {
        Box::pin(async move {
            let (_, _, Some(attachment)) = self.route(message)? else {
                return Ok(None);
            };
            let metadata = http::body_json(
                self.client
                    .get(format!(
                        "{}/{}?phone_number_id={}",
                        self.origin, attachment.id, self.phone
                    ))
                    .header(AUTHORIZATION, self.authorization.clone()),
            )
            .await?;
            if metadata["id"].as_str() != Some(attachment.id.as_str()) {
                return Err(Error::Payload);
            }
            if metadata["file_size"]
                .as_u64()
                .or_else(|| metadata["file_size"].as_str()?.parse().ok())
                .is_some_and(|size| size > MAX_ATTACHMENT_BYTES as u64)
            {
                return Err(Error::AttachmentLimit);
            }
            let url = metadata["url"]
                .as_str()
                .and_then(|url| Url::parse(url).ok())
                .ok_or(Error::Payload)?;
            let trusted = trusted_download(&url);
            #[cfg(test)]
            let trusted = trusted
                || (url.host_str() == Some("127.0.0.1")
                    && Url::parse(&self.origin)
                        .is_ok_and(|origin| origin.origin() == url.origin()));
            if !trusted {
                return Err(Error::Payload);
            }
            // The client does not follow redirects. The bearer token is sent
            // only to the configured Graph endpoint or these exact Meta hosts.
            let mut response = http::checked(
                self.client
                    .get(url)
                    .header(AUTHORIZATION, self.authorization.clone()),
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
            Attachment::new(attachment.name.clone(), bytes).map(Some)
        })
    }

    fn reply_with_attachment<'a>(
        &'a self,
        to: &'a Message,
        text: &'a str,
        attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(async move {
            let (contact, message, _) = self.route(to)?;
            if !text.is_empty() {
                check_text(text, CAPTION_LIMIT)?;
            }
            let (kind, mime) = the_upload_type(attachment)?;
            let file = Part::bytes(attachment.bytes().to_vec())
                .file_name(attachment.filename().to_owned())
                .mime_str(mime)
                .map_err(|_| Error::Payload)?;
            let uploaded = http::body_json(
                self.client
                    .post(format!("{}/{}/media", self.origin, self.phone))
                    .header(AUTHORIZATION, self.authorization.clone())
                    .multipart(
                        Form::new()
                            .text("messaging_product", "whatsapp")
                            .part("file", file),
                    ),
            )
            .await?;
            let id = uploaded["id"]
                .as_str()
                .filter(|id| numeric_id(id))
                .ok_or(Error::Payload)?;
            let mut media = json!({"id":id});
            if !text.is_empty() {
                media["caption"] = json!(text);
            }
            if kind == "document" {
                media["filename"] = json!(attachment.filename());
            }
            let mut payload = json!({
                "messaging_product":"whatsapp",
                "recipient_type":"individual",
                "context":{"message_id":message},
                "type":kind,
            });
            payload[kind] = media;
            self.send_message(contact, payload).await
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/whatsapp/media.rs"]
mod tests;
