use std::{fmt, sync::Arc};

use crate::Error;
#[cfg(feature = "formatting")]
use {
    crate::{Chat, Message, Receipt},
    std::{future::Future, pin::Pin},
};

/// Maximum file size per transfer. A provider may impose a lower limit.
pub const MAX_ATTACHMENT_BYTES: usize = 2 * 1024 * 1024;

/// Metadata available before the application chooses to fetch a file.
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct AttachmentInfo {
    pub filename: String,
    /// Declared byte size, or zero if the provider does not supply a size.
    pub size: usize,
}

/// A bounded, in-memory file. Its name is a display basename, never a path.
#[derive(Clone)]
pub struct Attachment {
    filename: String,
    bytes: Arc<[u8]>,
}

pub(crate) fn valid_filename(name: &str) -> bool {
    !name.trim().is_empty()
        && !matches!(name.trim(), "." | "..")
        && name.len() <= 255
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

impl Attachment {
    pub fn new(filename: impl Into<String>, bytes: Vec<u8>) -> Result<Self, Error> {
        let filename = filename.into();
        if !valid_filename(&filename) || bytes.len() > MAX_ATTACHMENT_BYTES {
            return Err(Error::AttachmentLimit);
        }
        Ok(Self {
            filename,
            bytes: bytes.into(),
        })
    }

    pub fn filename(&self) -> &str {
        &self.filename
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn info(&self) -> AttachmentInfo {
        AttachmentInfo {
            filename: self.filename.clone(),
            size: self.bytes.len(),
        }
    }

    /// Recognize common raster image signatures for provider presentation.
    /// This is not file validation or permission to render untrusted bytes.
    pub fn image_mime(&self) -> Option<&'static str> {
        let b = self.bytes();
        if b.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some("image/png")
        } else if b.starts_with(b"\xff\xd8\xff") {
            Some("image/jpeg")
        } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
            Some("image/gif")
        } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
            Some("image/webp")
        } else {
            None
        }
    }

    /// Transport hint. File extensions do not authenticate content.
    /// When serving files in a browser, prefer downloads over inline rendering.
    pub fn content_type(&self) -> &'static str {
        if let Some(image) = self.image_mime() {
            return image;
        }
        let suffix = self.filename.rsplit_once('.').map(|(_, suffix)| suffix);
        match suffix.map(str::to_ascii_lowercase).as_deref() {
            Some("txt") => "text/plain",
            Some("csv") => "text/csv",
            Some("md") => "text/markdown",
            Some("pdf") => "application/pdf",
            Some("zip") => "application/zip",
            Some("json") => "application/json",
            Some("doc") => "application/msword",
            Some("docx") => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
            Some("xls") => "application/vnd.ms-excel",
            Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Some("ppt") => "application/vnd.ms-powerpoint",
            Some("pptx") => {
                "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            }
            _ => "application/octet-stream",
        }
    }
}

impl fmt::Debug for Attachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Attachment")
            .field("info", &self.info())
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "formatting")]
pub type AttachmentFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

/// Optional attachment transport on an installed connector.
///
/// Authorize the sender before downloading, and treat files as untrusted input.
/// Delivery stays bound to the original message. Unknown delivery is not retried.
#[cfg(feature = "formatting")]
pub trait AttachmentChat: Chat {
    fn receive_attachment<'a>(
        &'a self,
        _message: &'a Message,
    ) -> AttachmentFuture<'a, Option<Attachment>> {
        Box::pin(std::future::ready(Err(Error::Unsupported)))
    }

    /// Send one file with a caption, or with an empty caption. Caption
    /// presentation and length are provider-specific.
    fn reply_with_attachment<'a>(
        &'a self,
        _to: &'a Message,
        _text: &'a str,
        _attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(std::future::ready(Err(Error::Unsupported)))
    }

    /// Send a file in the inbound context without creating a new thread on
    /// Slack or Mattermost. Never falls back from a thread to the main chat.
    fn reply_with_attachment_in_context<'a>(
        &'a self,
        to: &'a Message,
        text: &'a str,
        attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(async move {
            if to.context() == crate::ChatContext::Unknown {
                return Err(Error::Unsupported);
            }
            self.reply_with_attachment(to, text, attachment).await
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/attachment.rs"]
mod tests;
