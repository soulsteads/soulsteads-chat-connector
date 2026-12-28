//! REST and receipt transport for host-selected Mattermost destinations.
use crate::bot_http::{self, BotHttp, Platform, PreparedPost, SinglePosts, segment, string_id};
use serde_json::{Value, json};
use std::time::Duration;

pub struct HostPosts<'a>(BotHttp<'a>);

impl<'a> HostPosts<'a> {
    pub fn new(site: &'a str, token: &'a str) -> Self {
        Self(BotHttp::new(Platform::Mattermost, site, token))
    }

    /// Opt ordinary REST calls into HTTP 429 retries; confirmed posts stay single-attempt.
    pub fn with_rate_limit_retry(self, policy: bot_http::RateLimitRetry) -> Self {
        Self(self.0.with_rate_limit_retry(policy))
    }

    pub async fn identity(&self) -> Result<Value, bot_http::Error> {
        self.0.required_json("GET", "users/me", json!({})).await
    }

    pub async fn post(
        &self,
        channel: &str,
        thread: Option<&str>,
        text: &str,
    ) -> Result<String, bot_http::Error> {
        let body = post_body(channel, thread, text);
        let response = self.0.required_json("POST", "posts", body).await?;
        Ok(string_id(&response["id"]))
    }

    pub async fn edit(&self, id: &str, text: &str) -> Result<(), bot_http::Error> {
        let endpoint = format!("posts/{}/patch", segment(id));
        self.0
            .required_json("PUT", &endpoint, json!({"message":text}))
            .await?;
        Ok(())
    }

    pub async fn upload(
        &self,
        channel: &str,
        thread: &str,
        name: &str,
        mime: Option<&str>,
        bytes: Vec<u8>,
    ) -> Result<(), bot_http::Error> {
        let image_mime = mime.and_then(image_type);
        let filename = image_mime.map(|(_, ext)| image_filename(name, ext));
        let response = self
            .0
            .multipart(
                "files",
                "files",
                filename.as_deref().unwrap_or(name),
                image_mime.map(|(mime, _)| mime),
                bytes,
                &[("channel_id", channel)],
            )
            .await?;
        let ids = response["file_infos"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|file| file["id"].clone())
            .collect::<Vec<_>>();
        let mut body = post_body(channel, Some(thread), name);
        body["file_ids"] = json!(ids);
        self.0.required_json("POST", "posts", body).await?;
        Ok(())
    }

    pub fn confirmed(&self) -> Result<HostConfirmedPosts<'_>, HostPostError> {
        Ok(HostConfirmedPosts(
            self.0.single_posts(Duration::from_secs(40))?,
        ))
    }
}

fn post_body(channel: &str, thread: Option<&str>, text: &str) -> Value {
    let mut body = json!({"channel_id":channel,"message":text});
    if let Some(thread) = thread {
        body["root_id"] = thread.into();
    }
    body
}

pub struct HostConfirmedPosts<'a>(SinglePosts<'a>);
pub struct HostPostIntent<'a> {
    wire: PreparedPost,
    channel: &'a str,
    thread: &'a str,
    text: &'a str,
    bot: &'a str,
}

#[derive(Debug, thiserror::Error)]
pub enum HostPostError {
    #[error(transparent)]
    Http(#[from] bot_http::Error),
    #[error("Mattermost reply POST not acknowledged")]
    Unacknowledged,
    #[error("Mattermost reply POST not acknowledged ({0})")]
    Rejected(u16),
    #[error("Mattermost reply acknowledgement did not match the post")]
    Mismatch,
    #[error("Missing Mattermost reply post ID")]
    MissingId,
}

impl HostConfirmedPosts<'_> {
    /// Prepare a single attempt. The host owns when to record the intent and
    /// whether the resolved receipt may be committed to its own ledger.
    pub fn prepare<'a>(
        &self,
        channel: &'a str,
        thread: &'a str,
        text: &'a str,
        bot: &'a str,
    ) -> Result<HostPostIntent<'a>, HostPostError> {
        let wire = self
            .0
            .prepare("posts", &post_body(channel, Some(thread), text))?;
        Ok(HostPostIntent {
            wire,
            channel,
            thread,
            text,
            bot,
        })
    }
}

impl HostPostIntent<'_> {
    pub async fn send(self) -> Result<String, HostPostError> {
        let response = self
            .wire
            .send()
            .await
            .map_err(|_| HostPostError::Unacknowledged)?;
        if !(200..300).contains(&response.status()) {
            return Err(HostPostError::Rejected(response.status()));
        }
        let body = response.json().await?;
        if body["channel_id"] != self.channel
            || body["root_id"] != self.thread
            || body["user_id"] != self.bot
            || body["message"] != self.text
        {
            return Err(HostPostError::Mismatch);
        }
        body["id"]
            .as_str()
            // Host receipts preserve bounded, opaque IDs from existing
            // gateways. The standalone destination grammar is separate.
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            .map(str::to_owned)
            .ok_or(HostPostError::MissingId)
    }
}

fn image_type(mime: &str) -> Option<(&'static str, &'static str)> {
    match mime {
        "image/png" => Some(("image/png", "png")),
        "image/jpeg" => Some(("image/jpeg", "jpg")),
        "image/webp" => Some(("image/webp", "webp")),
        "image/gif" => Some(("image/gif", "gif")),
        _ => None,
    }
}

fn image_filename(caption: &str, extension: &str) -> String {
    let name = caption.trim();
    if name.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.eq_ignore_ascii_case(extension)
            || (extension == "jpg" && ext.eq_ignore_ascii_case("jpeg"))
    }) {
        return name.to_owned();
    }
    if name.is_empty() || name.len() + extension.len() + 1 > 256 {
        return format!("image.{extension}");
    }
    format!("{name}.{extension}")
}
