//! One-shot webhook transport for interactions admitted by the host.
use crate::bot_http::{self, BotHttp, Platform};
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::time::Instant;
use url::Url;

pub mod dispatch;

const EPHEMERAL: u64 = 64;

pub struct HostInteractionTransport(reqwest::Client);

impl HostInteractionTransport {
    pub fn new() -> Result<Self, bot_http::Error> {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map(Self)
            .map_err(|_| bot_http::Error::Client)
    }

    pub fn callback(
        &self,
        base: &str,
        interaction: u64,
        token: &str,
        deadline: Instant,
    ) -> Option<HostCallback> {
        if !valid_interaction_token(token) {
            return None;
        }
        let endpoint = format!("interactions/{interaction}/{token}/callback");
        let url = BotHttp::new(Platform::Discord, base, "")
            .url(&endpoint)
            .ok()?;
        Some(HostCallback {
            client: self.0.clone(),
            url,
            deadline,
            attempted: AtomicBool::new(false),
        })
    }

    pub fn original(
        &self,
        base: &str,
        application: &str,
        token: &str,
    ) -> Option<HostOriginalMessage> {
        if !super::valid_id(application) || !valid_interaction_token(token) {
            return None;
        }
        let endpoint = format!("webhooks/{application}/{token}/messages/@original");
        let url = BotHttp::new(Platform::Discord, base, "")
            .url(&endpoint)
            .ok()?;
        Some(HostOriginalMessage {
            client: self.0.clone(),
            url,
        })
    }
}

pub fn valid_interaction_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 256
        && !matches!(token, "." | "..")
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

pub struct HostCallback {
    client: reqwest::Client,
    url: Url,
    deadline: Instant,
    attempted: AtomicBool,
}

impl HostCallback {
    pub fn attempted(&self) -> bool {
        self.attempted.load(Ordering::Relaxed)
    }

    pub async fn send(&self, body: Value, receipt: bool) -> Option<HostCallbackResponse> {
        if self.attempted.swap(true, Ordering::Relaxed) {
            return None;
        }
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let mut request = self.client.post(self.url.clone()).timeout(remaining);
        if receipt {
            request = request.query(&[("with_response", "true")]);
        }
        // No Authorization header, retry, redirect, or forwarded URL/error.
        let response = request.json(&body).send().await.ok()?;
        response
            .status()
            .is_success()
            .then_some(HostCallbackResponse(response))
    }

    pub async fn private_text(&self, text: &str) -> bool {
        self.send(
            json!({"type":4,"data":{"content":text,"flags":EPHEMERAL,"allowed_mentions":{"parse":[]}}}),
            false,
        )
        .await
        .is_some()
    }

    /// Acknowledge a slash command privately before running host work.
    /// The caller can update the original response when the work settles.
    pub async fn defer_private_reply(&self) -> bool {
        self.send(json!({"type":5,"data":{"flags":EPHEMERAL}}), false)
            .await
            .is_some_and(|response| response.0.status() == reqwest::StatusCode::NO_CONTENT)
    }

    /// Send an ephemeral single-selection menu. A successful response must
    /// still confirm the private message ID in the host's selected channel.
    pub async fn private_picker<'a>(
        &self,
        text: &str,
        custom_id: &str,
        options: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Option<HostCallbackResponse> {
        if text.encode_utf16().count() > 2_000 || !select_field(custom_id) {
            return None;
        }
        let mut entries = Vec::new();
        for (label, value) in options {
            if entries.len() == 25 || !select_field(label) || !select_field(value) {
                return None;
            }
            entries.push(json!({"label":label,"value":value}));
        }
        if entries.is_empty() {
            return None;
        }
        self.send(
            json!({"type":4,"data":{
                "content":text,"flags":EPHEMERAL,"allowed_mentions":{"parse":[]},
                "components":[{"type":1,"components":[{
                    "type":3,"custom_id":custom_id,"min_values":1,"max_values":1,"options":entries
                }]}]
            }}),
            true,
        )
        .await
    }

    /// Send a row of private buttons with host-selected opaque IDs. The
    /// caller must validate the returned receipt before arming the buttons.
    pub async fn private_buttons<'a>(
        &self,
        text: &str,
        options: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Option<HostCallbackResponse> {
        if text.trim().is_empty() || text.encode_utf16().count() > 2_000 {
            return None;
        }
        let mut ids = Vec::new();
        let mut buttons = Vec::new();
        for (label, id) in options {
            if buttons.len() == 5
                || !select_field(label)
                || label.encode_utf16().count() > 80
                || !select_field(id)
                || ids.contains(&id)
            {
                return None;
            }
            ids.push(id);
            buttons.push(json!({"type":2,"style":2,"label":label,"custom_id":id}));
        }
        if buttons.is_empty() {
            return None;
        }
        self.send(
            json!({"type":4,"data":{
                "content":text,"flags":EPHEMERAL,"allowed_mentions":{"parse":[]},
                "components":[{"type":1,"components":buttons}]
            }}),
            true,
        )
        .await
    }

    /// Defer the component update once. Only an exact Discord 204 confirms
    /// acknowledgment; the caller decides whether and how to act on it.
    pub async fn defer_update(&self) -> bool {
        self.send(json!({"type":6}), false)
            .await
            .is_some_and(|response| response.status() == 204)
    }
}

pub struct HostCallbackResponse(reqwest::Response);

impl HostCallbackResponse {
    pub fn status(&self) -> u16 {
        self.0.status().as_u16()
    }

    /// Report the private message identity only if Discord confirms the exact
    /// channel. This does not admit subsequent clicks into the host's policy.
    pub async fn private_message_id(self, room: &str) -> Option<String> {
        if self.status() != 200 {
            return None;
        }
        let data = bot_http::read_body(self.0, 64 * 1024).await.ok()?;
        let callback: Value = serde_json::from_slice(&data).ok()?;
        let message = &callback["resource"]["message"];
        if callback["resource"]["type"] != 4 || !private_in(message, room) {
            return None;
        }
        message["id"]
            .as_str()
            .filter(|id| super::valid_id(id))
            .map(str::to_owned)
    }
}

pub fn private_in(message: &Value, room: &str) -> bool {
    message["channel_id"] == room && message_is_private(message)
}

fn message_is_private(message: &Value) -> bool {
    message["flags"]
        .as_u64()
        .is_some_and(|flags| flags & EPHEMERAL != 0)
}

fn select_field(text: &str) -> bool {
    !text.is_empty() && text.encode_utf16().count() <= 100 && !text.chars().any(char::is_control)
}

pub struct HostOriginalMessage {
    client: reqwest::Client,
    url: Url,
}

impl HostOriginalMessage {
    pub async fn clear_picker(self, text: &str) -> bool {
        self.client
            .patch(self.url)
            .timeout(Duration::from_secs(5))
            .json(&json!({"content":text,"components":[],"allowed_mentions":{"parse":[]}}))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }
}
