//! Bounded downloads bound to the host's already-admitted Mattermost post.
use crate::bot_http::{self, BotHttp, Platform};
use reqwest::{Url, header::CONTENT_TYPE};
use serde_json::Value;
use std::time::Duration;

const MAX_POSTED_FILES: usize = 4;

/// Attachment presence on the post, not permission to fetch anything.
#[derive(Debug, PartialEq, Eq)]
pub enum HostPostedFiles {
    /// No list, an empty list, or a non-array field.
    None,
    /// One entry per wire position, including repeated IDs and placeholders
    /// for malformed entries. The host decides what to admit and download.
    Ids(Vec<Option<String>>),
    /// The raw list exceeded the limit, even if some entries are repeated.
    TooMany,
}

impl HostPostedFiles {
    pub(super) fn from_post(post: &Value) -> Self {
        let Some(wire) = post["file_ids"].as_array().filter(|ids| !ids.is_empty()) else {
            return Self::None;
        };
        if wire.len() > MAX_POSTED_FILES {
            return Self::TooMany;
        }
        Self::Ids(
            wire.iter()
                .map(|entry| {
                    entry
                        .as_str()
                        .filter(|id| super::valid_id(id))
                        .map(str::to_owned)
                })
                .collect(),
        )
    }
}

pub struct HostAttachments<'a> {
    client: reqwest::Client,
    http: BotHttp<'a>,
    token: &'a str,
}

pub struct HostAttachment<'a> {
    host: &'a HostAttachments<'a>,
    url: Url,
    name: String,
    mime: String,
    size: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum HostAttachmentError {
    #[error(transparent)]
    Http(#[from] bot_http::Error),
    #[error("Invalid Mattermost attachment ID")]
    Id,
    #[error("Mattermost attachment metadata was unavailable")]
    Metadata,
    #[error("Mattermost attachment does not belong to the admitted post")]
    Binding,
    #[error("Mattermost attachment download was refused or too large")]
    Download,
    #[error("Mattermost attachment is over the allowed byte limit")]
    SizeLimit,
    #[error("Mattermost attachment download type differs from its metadata")]
    MediaType,
    #[error("Mattermost attachment size differs from its metadata")]
    SizeMismatch,
}

impl<'a> HostAttachments<'a> {
    pub fn new(site: &'a str, token: &'a str) -> Result<Self, HostAttachmentError> {
        Ok(Self {
            client: bot_http::client(Duration::from_secs(12))?,
            http: BotHttp::new(Platform::Mattermost, site, token),
            token,
        })
    }

    pub async fn lookup(
        &self,
        id: &str,
        post: &str,
        channel: &str,
    ) -> Result<HostAttachment<'_>, HostAttachmentError> {
        use HostAttachmentError as Error;
        if !super::valid_id(id) {
            return Err(Error::Id);
        }
        let response = self
            .client
            .get(self.http.url(&format!("files/{id}/info"))?)
            .bearer_auth(self.token)
            .send()
            .await
            .map_err(|_| Error::Metadata)?;
        if !response.status().is_success() {
            return Err(Error::Metadata);
        }
        let data = bot_http::read_json(response).await?;
        if data["id"] != id || data["post_id"] != post || data["channel_id"] != channel {
            return Err(Error::Binding);
        }
        Ok(HostAttachment {
            host: self,
            url: self.http.url(&format!("files/{id}"))?,
            name: data["name"].as_str().ok_or(Error::Metadata)?.into(),
            mime: data["mime_type"].as_str().unwrap_or("").into(),
            size: data["size"].as_u64().ok_or(Error::Metadata)?,
        })
    }
}

impl HostAttachment<'_> {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn mime(&self) -> &str {
        &self.mime
    }

    pub async fn read(&self, limit: usize) -> Result<Vec<u8>, HostAttachmentError> {
        use HostAttachmentError as Error;
        if self.size > limit as u64 {
            return Err(Error::SizeLimit);
        }
        let response = self
            .host
            .client
            .get(self.url.clone())
            .bearer_auth(self.host.token)
            .send()
            .await
            .map_err(|_| Error::Download)?;
        if !response.status().is_success()
            || response.content_length().is_some_and(|n| n > limit as u64)
        {
            return Err(Error::Download);
        }
        if let Some(actual) = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|header| header.to_str().ok())
        {
            let actual = media_type(actual);
            if actual != media_type(&self.mime) && actual != "application/octet-stream" {
                return Err(Error::MediaType);
            }
        }
        let bytes = bot_http::read_body(response, limit).await?;
        if bytes.len() as u64 != self.size {
            return Err(Error::SizeMismatch);
        }
        Ok(bytes)
    }
}

fn media_type(value: &str) -> &str {
    value.split(';').next().unwrap_or_default().trim()
}
