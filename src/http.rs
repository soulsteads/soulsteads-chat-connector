use crate::Error;
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use std::time::Duration;

#[cfg(any(
    feature = "discord",
    feature = "slack",
    feature = "telegram",
    feature = "mattermost",
    feature = "matrix",
    feature = "whatsapp"
))]
pub(crate) fn client(timeout: Duration) -> Result<Client, Error> {
    request_client(timeout, !cfg!(test))
}

pub(crate) fn request_client(timeout: Duration, https_only: bool) -> Result<Client, Error> {
    Client::builder()
        .https_only(https_only)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .build()
        .map_err(|_| Error::Configuration)
}

/// Never attach the underlying request, URL, headers, or response body to an
/// error: Telegram credentials are in the URL and Slack credentials in headers.
#[cfg(any(
    feature = "discord",
    feature = "slack",
    feature = "telegram",
    feature = "mattermost",
    feature = "matrix",
    feature = "whatsapp"
))]
pub(crate) async fn body_json(request: RequestBuilder) -> Result<Value, Error> {
    body_json_with_limit(request, 2 * 1024 * 1024).await
}

pub(crate) async fn body_json_with_limit(
    request: RequestBuilder,
    limit: usize,
) -> Result<Value, Error> {
    read_json(checked(request).await?, limit).await
}

async fn read_json(mut response: reqwest::Response, limit: usize) -> Result<Value, Error> {
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err(Error::Payload);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
        if chunk.len() > limit - bytes.len() {
            return Err(Error::Payload);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Payload)
}

fn retry_after_seconds(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        value
            .as_f64()
            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
            .map(|seconds| seconds.ceil() as u64)
    })
}

/// Check HTTP success without requiring a body. Never retain response details.
pub(crate) async fn checked(request: RequestBuilder) -> Result<reqwest::Response, Error> {
    let response = request.send().await.map_err(|_| Error::Transport)?;
    let status = response.status();
    if status.as_u16() == 429 {
        // A malformed or truncated hint must not obscure the HTTP status.
        let header = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value.ceil() as u64);
        let retry_after_seconds = match header {
            Some(delay) => Some(delay),
            None => read_json(response, 8192).await.ok().and_then(|body| {
                // Telegram uses nested seconds, Discord fractional seconds,
                // and older Matrix homeservers milliseconds.
                retry_after_seconds(&body["parameters"]["retry_after"])
                    .or_else(|| retry_after_seconds(&body["retry_after"]))
                    .or_else(|| body["retry_after_ms"].as_u64().map(|ms| ms.div_ceil(1000)))
            }),
        };
        return Err(Error::RateLimited {
            retry_after_seconds,
        });
    }
    if !status.is_success() {
        return Err(Error::Rejected(status.as_u16()));
    }
    Ok(response)
}

#[cfg(any(feature = "slack", feature = "telegram"))]
pub(crate) async fn json(request: RequestBuilder) -> Result<Value, Error> {
    acknowledged(body_json(request).await?)
}

#[cfg(feature = "telegram")]
pub(crate) async fn json_with_limit(request: RequestBuilder, limit: usize) -> Result<Value, Error> {
    acknowledged(body_json_with_limit(request, limit).await?)
}

#[cfg(any(feature = "slack", feature = "telegram"))]
fn acknowledged(value: Value) -> Result<Value, Error> {
    match value["ok"].as_bool() {
        Some(true) => Ok(value),
        Some(false) if value["error_code"] == 429 || value["error"] == "ratelimited" => {
            Err(Error::RateLimited {
                retry_after_seconds: retry_after_seconds(&value["parameters"]["retry_after"]),
            })
        }
        Some(false) => Err(Error::ProviderRejected),
        None => Err(Error::Payload),
    }
}
