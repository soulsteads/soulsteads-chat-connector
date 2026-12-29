//! REST operations for host-selected Discord destinations.
use crate::bot_http::{
    BotHttp, Error, Platform, PreparedPost, RateLimitRetry, SinglePosts, TypingRefresh, segment,
    string_id,
};
use serde_json::{Value, json};
use std::time::Duration;

pub struct HostPosts<'a>(BotHttp<'a>);

pub enum HostPost<'a> {
    Reply { to: &'a str },
    Activity,
    ActivityReply { to: &'a str },
}

impl<'a> HostPosts<'a> {
    pub fn new(site: &'a str, token: &'a str) -> Self {
        Self(BotHttp::new(Platform::Discord, site, token))
    }

    /// Opt ordinary REST calls into HTTP 429 retries; typing stays single-attempt.
    pub fn with_rate_limit_retry(self, policy: RateLimitRetry) -> Self {
        Self(self.0.with_rate_limit_retry(policy))
    }

    pub async fn identity(&self) -> Result<Value, Error> {
        self.0.required_json("GET", "users/@me", json!({})).await
    }

    pub async fn discover_gateway(&self) -> Result<String, Error> {
        let response = self.0.json("GET", "gateway/bot", json!({})).await?;
        eprintln!("Discord Gateway: discovery HTTP {}", response.status);
        response.required(Platform::Discord)?["url"]
            .as_str()
            .map(str::to_owned)
            .ok_or(Error::Payload)
    }

    pub async fn post(
        &self,
        channel: &str,
        text: &str,
        post: HostPost<'_>,
    ) -> Result<String, Error> {
        let mut body = json!({"content":text,"allowed_mentions":{"parse":[]}});
        match post {
            HostPost::Reply { to } => {
                body["flags"] = 4.into();
                body["message_reference"] = json!({"message_id":to});
            }
            HostPost::Activity => {}
            HostPost::ActivityReply { to } => {
                body["flags"] = 4.into();
                body["message_reference"] = json!({"message_id":to,"fail_if_not_exists":false});
                body["allowed_mentions"]["replied_user"] = false.into();
            }
        }
        let endpoint = format!("channels/{}/messages", segment(channel));
        let response = self.0.required_json("POST", &endpoint, body).await?;
        Ok(string_id(&response["id"]))
    }

    pub async fn edit(&self, channel: &str, id: &str, text: &str) -> Result<(), Error> {
        let endpoint = format!("channels/{}/messages/{}", segment(channel), segment(id));
        self.0
            .required_json(
                "PATCH",
                &endpoint,
                json!({"content":text,"allowed_mentions":{"parse":[]}}),
            )
            .await?;
        Ok(())
    }

    pub async fn upload(
        &self,
        channel: &str,
        source: &str,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<(), Error> {
        let endpoint = format!("channels/{}/messages", segment(channel));
        let mut body =
            json!({"allowed_mentions":{"parse":[]},"attachments":[{"id":0,"filename":name}]});
        if !source.is_empty() {
            body["message_reference"] = json!({"message_id":source,"fail_if_not_exists":false});
        }
        self.0
            .multipart(
                &endpoint,
                "files[0]",
                name,
                None,
                bytes,
                &[("payload_json", &body.to_string())],
            )
            .await?;
        Ok(())
    }

    pub fn typing(&self) -> Result<HostTyping<'_>, Error> {
        Ok(HostTyping(self.0.single_posts(Duration::from_secs(2))?))
    }

    /// Start a Tokio task that refreshes typing every eight seconds for this
    /// channel. Keep the guard for as long as typing is visible.
    pub fn start_typing(&self, channel: &str) -> Result<TypingRefresh, Error> {
        let request = self.typing()?.prepare(channel)?;
        Ok(request.refresh_typing(Duration::from_secs(8)))
    }
}

pub struct HostTyping<'a>(SinglePosts<'a>);

impl HostTyping<'_> {
    pub async fn throttled(&self, channel: &str) -> Result<bool, Error> {
        Ok(self.prepare(channel)?.send().await?.status() == 429)
    }

    fn prepare(&self, channel: &str) -> Result<PreparedPost, Error> {
        self.0
            .prepare(&format!("channels/{}/typing", segment(channel)), &json!({}))
    }
}
