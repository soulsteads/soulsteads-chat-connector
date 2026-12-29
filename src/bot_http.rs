//! Shared bounded JSON transport for hosts with an existing bot event loop.
//! The host retains admission, routing, and delivery receipt decisions.

use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, multipart};
use serde_json::Value;
use std::time::Duration;
use url::Url;

const MAX_BODY: usize = 2 * 1024 * 1024;

/// Host opt-in for replay after an explicit rate-limit refusal. The host
/// chooses the maximum number of retries and the wait from the provider's
/// optional delay hint, in seconds. A budget applies to one call only.
#[derive(Clone, Copy)]
pub struct RateLimitRetry {
    remaining: u8,
    delay: fn(Option<f64>) -> Duration,
}

impl RateLimitRetry {
    pub const fn new(max_retries: u8, delay: fn(Option<f64>) -> Duration) -> Self {
        Self {
            remaining: max_retries,
            delay,
        }
    }

    fn next_delay(&mut self, hint: Option<f64>) -> Option<Duration> {
        self.remaining = self.remaining.checked_sub(1)?;
        Some((self.delay)(hint))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    Discord,
    Mattermost,
    Matrix,
    Slack,
    Telegram,
}

impl Platform {
    pub fn name(self) -> &'static str {
        match self {
            Self::Discord => "discord",
            Self::Mattermost => "mattermost",
            Self::Matrix => "matrix",
            Self::Slack => "slack",
            Self::Telegram => "telegram",
        }
    }

    fn rate_limit_refused(self, status: StatusCode, body: &Value) -> bool {
        // An envelope cannot reclassify an ambiguous upstream failure.
        status == StatusCode::TOO_MANY_REQUESTS
            || (self == Self::Telegram
                && status.is_success()
                && body["ok"].as_bool() == Some(false)
                && body["error_code"].as_u64() == Some(429))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Invalid connector base URL")]
    BaseUrl,
    #[error("Invalid connector HTTP method")]
    Method,
    #[error("Could not prepare connector HTTP request")]
    Request,
    #[error("Could not prepare connector HTTP client")]
    Client,
    #[error("{} transport request failed", .0.name())]
    Transport(Platform),
    #[error("{} rate-limit retries exhausted (429)", .0.name())]
    RateLimited(Platform),
    #[error("Platform response stream failed")]
    BodyStream,
    #[error("Platform response too large")]
    BodyLimit,
    #[error("Platform returned invalid JSON")]
    Json,
    #[error("Platform returned an incomplete response")]
    Payload,
    #[error("{} API rejected request ({})", .0.name(), .1)]
    Rejected(Platform, u16),
    #[error("Invalid upload media type")]
    MediaType,
    #[error("Upload transport failed")]
    UploadTransport,
    #[error("Upload rate-limit retries exhausted")]
    UploadRateLimited,
    #[error("Upload rejected")]
    UploadRejected,
}

/// One completed call after any opted-in rate-limit handling. Provider-specific
/// acknowledgment and receipt checks still apply. Do not log response bodies.
pub struct JsonResponse {
    pub status: u16,
    pub body: Value,
}

pub struct SinglePosts<'a> {
    client: Client,
    api: &'a BotHttp<'a>,
}

impl SinglePosts<'_> {
    pub fn prepare(&self, endpoint: &str, body: &Value) -> Result<PreparedPost, Error> {
        let request = self
            .api
            .authorize(self.client.post(self.api.url(endpoint)?).json(body))
            .build()
            .map_err(|_| Error::Request)?;
        Ok(PreparedPost {
            client: self.client.clone(),
            request,
            platform: self.api.platform,
        })
    }
}

impl JsonResponse {
    /// Check the status and any provider success envelope before using the body.
    pub fn required(self, platform: Platform) -> Result<Value, Error> {
        if !(200..300).contains(&self.status)
            || self.body["ok"] == false
            || (platform == Platform::Slack && self.body["ok"] != true)
        {
            return Err(Error::Rejected(platform, self.status));
        }
        Ok(self.body)
    }
}

#[cfg(any(feature = "discord", feature = "mattermost"))]
pub(crate) fn string_id(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        _ => String::new(),
    }
}

#[cfg(any(feature = "discord", feature = "mattermost"))]
pub(crate) fn segment(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// A validated POST that has not been sent. A durable host can record its
/// receipt intent between request preparation and transmission.
pub struct PreparedPost {
    client: Client,
    request: reqwest::Request,
    platform: Platform,
}

impl PreparedPost {
    pub async fn send(self) -> Result<SingleResponse, Error> {
        self.client
            .execute(self.request)
            .await
            .map(SingleResponse)
            .map_err(|_| Error::Transport(self.platform))
    }

    #[cfg(any(feature = "discord", feature = "telegram"))]
    pub(crate) fn refresh_typing(self, period: Duration) -> TypingRefresh {
        TypingRefresh(tokio::spawn(async move {
            let mut ticks = tokio::time::interval(period);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticks.tick().await;
                let Some(request) = self.request.try_clone() else {
                    return;
                };
                if self
                    .client
                    .execute(request)
                    .await
                    .is_ok_and(|response| response.status() == StatusCode::TOO_MANY_REQUESTS)
                {
                    return;
                }
            }
        }))
    }
}

/// A provider typing task which refreshes immediately, then at the provider's
/// cadence. HTTP 429 ends the task. Dropping the guard cancels its pending work.
#[cfg(any(feature = "discord", feature = "telegram"))]
#[must_use = "dropping the guard stops typing refresh"]
pub struct TypingRefresh(tokio::task::JoinHandle<()>);

#[cfg(any(feature = "discord", feature = "telegram"))]
impl TypingRefresh {
    /// Cancel the refresh and wait for its task to exit.
    pub async fn stop(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

#[cfg(any(feature = "discord", feature = "telegram"))]
impl Drop for TypingRefresh {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Response to one non-retried request. Typing needs only the status.
pub struct SingleResponse(Response);

impl SingleResponse {
    pub fn status(&self) -> u16 {
        self.0.status().as_u16()
    }

    #[cfg(feature = "telegram")]
    pub(crate) async fn bytes(self) -> Result<Vec<u8>, Error> {
        read_body(self.0, MAX_BODY).await
    }

    pub async fn json(self) -> Result<Value, Error> {
        read_json(self.0).await
    }
}

/// Result of a bounded, non-consuming provider identity check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdentityProbe {
    Authenticated,
    WebhookConflict,
    BotAuthenticatedAppPending,
}

/// Fixed Telegram credential path syntax. Never send a path-shaped token.
pub fn valid_telegram_token(token: &str) -> bool {
    token.len() <= 512
        && token.split_once(':').is_some_and(|(id, key)| {
            !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_digit())
                && !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}

/// Borrows the host's explicitly configured provider endpoint and credential.
/// The endpoint is trusted configuration, not a URL taken from an incoming event.
pub struct BotHttp<'a> {
    platform: Platform,
    base: &'a str,
    token: &'a str,
    rate_limit_retry: Option<RateLimitRetry>,
}

impl<'a> BotHttp<'a> {
    pub fn new(platform: Platform, base: &'a str, token: &'a str) -> Self {
        Self {
            platform,
            base,
            token,
            rate_limit_retry: None,
        }
    }

    /// Opt ordinary JSON and multipart calls into retries on an HTTP 429 or
    /// an explicit Telegram throttle refusal in a successful HTTP response.
    /// Prepared single POSTs and identity probes never use this policy.
    pub fn with_rate_limit_retry(mut self, policy: RateLimitRetry) -> Self {
        self.rate_limit_retry = Some(policy);
        self
    }

    /// Check only read-only identity endpoints, without proxy, retries, or
    /// redirects. The host must first admit the configured endpoint and token.
    /// The result does not authorize starting a consumer or editing webhooks.
    pub async fn probe_identity(&self, request_timeout: Duration) -> Option<IdentityProbe> {
        async fn value(request: RequestBuilder) -> Option<Value> {
            const LIMIT: usize = 32 * 1024;
            let response = request.send().await.ok()?;
            if !response.status().is_success()
                || response.content_length().is_some_and(|n| n > LIMIT as u64)
            {
                return None;
            }
            let bytes = read_body(response, LIMIT).await.ok()?;
            serde_json::from_slice(&bytes).ok()
        }
        fn field(value: &Value, key: &str) -> bool {
            value[key].as_str().is_some_and(|part| !part.is_empty())
        }
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .timeout(request_timeout)
            .build()
            .ok()?;
        let identity = |method: Method, endpoint: &str| {
            Some(self.authorize(client.request(method, self.url(endpoint).ok()?)))
        };
        if self.platform == Platform::Telegram {
            if !valid_telegram_token(self.token) {
                return None;
            }
            let bot = value(identity(Method::POST, "getMe")?).await?;
            if bot["ok"] != true
                || bot["result"]["is_bot"] != true
                || !bot["result"]["id"].as_i64().is_some_and(|id| id > 0)
            {
                return None;
            }
            let webhook = value(identity(Method::POST, "getWebhookInfo")?).await?;
            return match (webhook["ok"].as_bool(), webhook["result"]["url"].as_str()) {
                (Some(true), Some("")) => Some(IdentityProbe::Authenticated),
                (Some(true), Some(_)) => Some(IdentityProbe::WebhookConflict),
                _ => None,
            };
        }
        let (method, endpoint) = match self.platform {
            Platform::Discord => (Method::GET, "users/@me"),
            Platform::Mattermost => (Method::GET, "users/me"),
            Platform::Matrix => (Method::GET, "account/whoami"),
            Platform::Slack => (Method::POST, "auth.test"),
            Platform::Telegram => unreachable!(),
        };
        let response = value(identity(method, endpoint)?).await?;
        match self.platform {
            Platform::Discord if response["bot"] == true && field(&response, "id") => {
                Some(IdentityProbe::Authenticated)
            }
            Platform::Mattermost if field(&response, "id") => Some(IdentityProbe::Authenticated),
            Platform::Matrix if field(&response, "user_id") => Some(IdentityProbe::Authenticated),
            Platform::Slack if response["ok"] == true && field(&response, "user_id") => {
                Some(IdentityProbe::BotAuthenticatedAppPending)
            }
            _ => None,
        }
    }

    /// A reusable session for single POSTs with no redirects or retries.
    pub fn single_posts(&self, timeout: Duration) -> Result<SinglePosts<'_>, Error> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(timeout)
            .build()
            .map_err(|_| Error::Client)?;
        Ok(SinglePosts { client, api: self })
    }

    #[cfg(any(feature = "discord", feature = "mattermost"))]
    pub(crate) async fn required_json(
        &self,
        method: &str,
        endpoint: &str,
        body: Value,
    ) -> Result<Value, Error> {
        self.json(method, endpoint, body)
            .await?
            .required(self.platform)
    }

    /// Buffer at most 2 MiB and never follow redirects. Make one attempt unless
    /// the host has opted into retrying explicit rate-limit refusals. On transport
    /// errors, never echo a request or URL (Telegram puts credentials in the path).
    pub async fn json(
        &self,
        method: &str,
        endpoint: &str,
        body: Value,
    ) -> Result<JsonResponse, Error> {
        let client = client(Duration::from_secs(40))?;
        let url = self.url(endpoint)?;
        let method = Method::from_bytes(method.as_bytes()).map_err(|_| Error::Method)?;
        let mut retries = self.rate_limit_retry;
        loop {
            let request = client.request(method.clone(), url.clone());
            let request = if method == Method::GET {
                if body.is_object() {
                    request.query(&body)
                } else {
                    request
                }
            } else if self.platform == Platform::Slack && endpoint == "files.getUploadURLExternal" {
                request.form(&body)
            } else if self.platform == Platform::Slack && body.is_null() {
                request
            } else {
                request.json(&body)
            };
            let response = self
                .authorize(request)
                .send()
                .await
                .map_err(|_| Error::Transport(self.platform))?;
            let status = response.status();
            let retry_header = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<f64>().ok());
            let body = match read_json(response).await {
                Ok(body) => body,
                Err(_)
                    if matches!(self.platform, Platform::Telegram | Platform::Slack)
                        && status == StatusCode::TOO_MANY_REQUESTS
                        && retry_header.is_some_and(|delay| delay.is_finite() && delay >= 0.0) =>
                {
                    Value::Null
                }
                Err(error) => return Err(error),
            };
            if self.platform.rate_limit_refused(status, &body)
                && let Some(retry) = &mut retries
            {
                let delay = retry
                    .next_delay(body["parameters"]["retry_after"].as_f64().or(retry_header))
                    .ok_or(Error::RateLimited(self.platform))?;
                tokio::time::sleep(delay).await;
                continue;
            }
            return Ok(JsonResponse {
                status: status.as_u16(),
                body,
            });
        }
    }

    /// Buffer one multipart file and text fields. Recreate the request only
    /// on a decoded rate-limit refusal and only when the host opted in.
    pub async fn multipart(
        &self,
        endpoint: &str,
        field: &str,
        name: &str,
        mime: Option<&str>,
        bytes: Vec<u8>,
        fields: &[(&str, &str)],
    ) -> Result<Value, Error> {
        let client = client(Duration::from_secs(40))?;
        let url = self.url(endpoint)?;
        let mut retries = self.rate_limit_retry;
        loop {
            let mut part = multipart::Part::bytes(bytes.clone()).file_name(name.to_owned());
            if let Some(mime) = mime {
                part = part.mime_str(mime).map_err(|_| Error::MediaType)?;
            }
            let mut form = multipart::Form::new();
            for &(name, value) in fields {
                form = form.text(name.to_owned(), value.to_owned());
            }
            let response = self
                .authorize(
                    client
                        .post(url.clone())
                        .multipart(form.part(field.to_owned(), part)),
                )
                .send()
                .await
                .map_err(|_| Error::UploadTransport)?;
            let status = response.status();
            let body = read_json(response).await?;
            if self.platform.rate_limit_refused(status, &body)
                && let Some(retry) = &mut retries
            {
                let delay = retry
                    .next_delay(body["parameters"]["retry_after"].as_f64())
                    .ok_or(Error::UploadRateLimited)?;
                tokio::time::sleep(delay).await;
                continue;
            }
            return if status.is_success() && body["ok"] != false {
                Ok(body)
            } else {
                Err(Error::UploadRejected)
            };
        }
    }

    pub(crate) fn url(&self, endpoint: &str) -> Result<Url, Error> {
        let mut url = Url::parse(self.base).map_err(|_| Error::BaseUrl)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(Error::BaseUrl);
        }
        let prefix = match self.platform {
            Platform::Discord => "api/v10".into(),
            Platform::Mattermost => "api/v4".into(),
            Platform::Matrix => "_matrix/client/v3".into(),
            Platform::Slack => "api".into(),
            Platform::Telegram => format!("bot{}", self.token),
        };
        url.set_path(&format!(
            "{}/{}/{}",
            url.path().trim_end_matches('/'),
            prefix,
            endpoint.trim_start_matches('/')
        ));
        Ok(url)
    }

    fn authorize(&self, request: RequestBuilder) -> RequestBuilder {
        match self.platform {
            Platform::Discord => request.header(
                reqwest::header::AUTHORIZATION,
                format!("Bot {}", self.token),
            ),
            Platform::Mattermost | Platform::Matrix | Platform::Slack => {
                request.bearer_auth(self.token)
            }
            Platform::Telegram => request,
        }
    }
}

pub(crate) fn client(timeout: Duration) -> Result<Client, Error> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(timeout)
        .build()
        .map_err(|_| Error::Client)
}

pub(crate) async fn read_json(response: Response) -> Result<Value, Error> {
    if response.status() == StatusCode::NO_CONTENT {
        return Ok(Value::Null);
    }
    let bytes = read_body(response, MAX_BODY).await?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Json)
}

pub(crate) async fn read_body(mut response: Response, limit: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::BodyStream)? {
        if chunk.len() > limit - bytes.len() {
            return Err(Error::BodyLimit);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod response_tests {
    use super::{Error, JsonResponse, Platform};
    use serde_json::{Value, json};

    #[test]
    fn required_response_respects_each_provider_envelope() {
        let required = |platform, status, body| JsonResponse { status, body }.required(platform);
        assert!(required(Platform::Discord, 204, Value::Null).is_ok());
        assert!(required(Platform::Mattermost, 200, json!({"id":"post"})).is_ok());
        assert!(required(Platform::Slack, 200, json!({"ok":true})).is_ok());
        assert!(matches!(
            required(Platform::Slack, 200, json!({})),
            Err(Error::Rejected(Platform::Slack, 200))
        ));
        assert!(matches!(
            required(Platform::Mattermost, 200, json!({"ok":false})),
            Err(Error::Rejected(Platform::Mattermost, 200))
        ));
        assert!(matches!(
            required(Platform::Discord, 503, json!({"ok":true})),
            Err(Error::Rejected(Platform::Discord, 503))
        ));
    }

    #[cfg(any(feature = "discord", feature = "telegram"))]
    #[tokio::test]
    async fn typing_refresh_stops_on_throttle() {
        use super::{BotHttp, Duration};
        use axum::{Json, Router, http::StatusCode, routing::post};
        use tokio::{net::TcpListener, sync::mpsc, time::timeout};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        let (sent, mut bodies) = mpsc::unbounded_channel();
        let first = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let router = Router::new().fallback(post(move |Json(body): Json<Value>| {
            let sent = sent.clone();
            let first = first.clone();
            async move {
                sent.send(body).unwrap();
                if first.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::TOO_MANY_REQUESTS
                }
            }
        }));
        let peer = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let typing = json!({"action":"typing"});
        let guard = BotHttp::new(Platform::Discord, &site, "fixture")
            .single_posts(Duration::from_secs(2))
            .unwrap()
            .prepare("typing", &typing)
            .unwrap()
            .refresh_typing(Duration::from_millis(30));
        for _ in 0..2 {
            assert_eq!(
                timeout(Duration::from_secs(2), bodies.recv())
                    .await
                    .unwrap(),
                Some(typing.clone())
            );
        }
        assert!(
            timeout(Duration::from_millis(120), bodies.recv())
                .await
                .is_err()
        );
        guard.stop().await;
        peer.abort();
    }
}
