use super::MatrixRoom;
use matrix_sdk::ruma::{
    MxcUri,
    events::room::{MediaSource, message::FileMessageEventContent},
};
use reqwest::{Client, Url};
use std::time::Duration;

pub const MAX_TEXT_FILE_BYTES: usize = 256 * 1024;

/// File event metadata, with its media source kept inside the Connector.
pub struct RoomFile(pub(super) FileMessageEventContent);

impl RoomFile {
    /// Original event body, including the filename on an uncaptioned file.
    pub fn body(&self) -> &str {
        &self.0.body
    }

    pub fn filename(&self) -> &str {
        self.0.filename()
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TextFileError {
    #[error("Encrypted file attachments are not supported by this text-file path")]
    Encrypted,
    #[error("Only .md and .txt files with a valid filename are supported")]
    InvalidFilename,
    #[error("Unsupported attachment media type")]
    UnsupportedMime,
    #[error("Attachment exceeds the 256 KiB limit")]
    TooLarge,
    #[error("Invalid Matrix media URI")]
    InvalidMedia,
    #[error("Invalid Matrix homeserver URL")]
    InvalidHomeserver,
    #[error("Matrix attachment authentication unavailable")]
    Unauthenticated,
    #[error("Matrix attachment download failed or timed out")]
    DownloadFailed,
    #[error("Matrix attachment download refused a redirect")]
    Redirect,
    #[error("Matrix attachment download failed (HTTP {0})")]
    Rejected(u16),
    #[error("Matrix attachment read failed or timed out")]
    ReadFailed,
    #[error("Attachment is not valid UTF-8 text")]
    InvalidText,
    #[error("Attachment contains binary data")]
    Binary,
}

fn candidate(filename: &str) -> bool {
    if filename.len() > 512
        || filename
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
    {
        return false;
    }
    let lower = filename.to_ascii_lowercase();
    (lower.ends_with(".md") && lower.len() > 3) || (lower.ends_with(".txt") && lower.len() > 4)
}

fn url(homeserver: &str, mxc: &MxcUri) -> Result<Url, TextFileError> {
    let (server, media) = mxc.parts().map_err(|_| TextFileError::InvalidMedia)?;
    let mut base = Url::parse(homeserver).map_err(|_| TextFileError::InvalidHomeserver)?;
    if !matches!(base.scheme(), "http" | "https")
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return Err(TextFileError::InvalidHomeserver);
    }
    base.path_segments_mut()
        .map_err(|_| TextFileError::InvalidHomeserver)?
        .pop_if_empty()
        .extend([
            "_matrix",
            "client",
            "v1",
            "media",
            "download",
            server.as_str(),
            media,
        ]);
    Ok(base)
}

fn supported_mime(mime: &str) -> bool {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        mime.as_str(),
        "text/plain" | "text/markdown" | "application/octet-stream"
    )
}

impl MatrixRoom {
    /// Download a bounded, unencrypted text attachment from this session's
    /// homeserver, never from an arbitrary URL or through a redirect. Encrypted
    /// media is refused even when the gateway supports encrypted rooms.
    pub async fn download_text_file(&self, file: &RoomFile) -> Result<String, TextFileError> {
        let MediaSource::Plain(mxc) = &file.0.source else {
            return Err(TextFileError::Encrypted);
        };
        if !candidate(file.filename()) {
            return Err(TextFileError::InvalidFilename);
        }
        let info = file.0.info.as_deref();
        let declared_mime = info.and_then(|info| info.mimetype.as_deref()).unwrap_or("");
        if !declared_mime.is_empty() && !supported_mime(declared_mime) {
            return Err(TextFileError::UnsupportedMime);
        }
        if info
            .and_then(|info| info.size)
            .is_some_and(|size| u64::from(size) > MAX_TEXT_FILE_BYTES as u64)
        {
            return Err(TextFileError::TooLarge);
        }
        let session = self.0.client();
        let url = url(session.homeserver().as_str(), mxc)?;
        let token = session
            .access_token()
            .ok_or(TextFileError::Unauthenticated)?;
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| TextFileError::DownloadFailed)?;
        let mut response = client
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| TextFileError::DownloadFailed)?;
        if response.status().is_redirection() {
            return Err(TextFileError::Redirect);
        }
        if !response.status().is_success() {
            return Err(TextFileError::Rejected(response.status().as_u16()));
        }
        if response
            .content_length()
            .is_some_and(|size| size > MAX_TEXT_FILE_BYTES as u64)
        {
            return Err(TextFileError::TooLarge);
        }
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or(declared_mime);
        if !mime.is_empty() && !supported_mime(mime) {
            return Err(TextFileError::UnsupportedMime);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| TextFileError::ReadFailed)?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_TEXT_FILE_BYTES {
                return Err(TextFileError::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        let text = String::from_utf8(bytes).map_err(|_| TextFileError::InvalidText)?;
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\u{000c}'))
        {
            return Err(TextFileError::Binary);
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests;
