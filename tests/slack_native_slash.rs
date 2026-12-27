#![cfg(feature = "slack")]

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::post,
};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use soulsteads_chat_connector::{
    Provider,
    access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
    commands::{CommandCatalog, CommandSpec},
    slack::Slack,
};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
struct Host {
    connector: Arc<Slack>,
    seen: Arc<Mutex<HashSet<String>>>,
}

async fn webhook(State(h): State<Host>, headers: HeaderMap, body: Bytes) -> Response {
    let field = |key: &str| {
        headers
            .get(key)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    let items = [CommandSpec {
        name: "reasoning",
        description: "Choose an effort",
    }];
    let catalog = CommandCatalog::new(&items).unwrap();
    let rules = [AccessRule {
        provider: Provider::Slack,
        conversation: "C123",
        context: ContextScope::Main,
        sender: SenderScope::Exact("U456"),
        interaction: Interaction::Command,
    }];
    let Ok(call) = h.connector.slash_command(
        &catalog,
        field("x-slack-request-timestamp"),
        field("x-slack-signature"),
        field("content-type"),
        &body,
        &AccessPolicy::new(&rules),
    ) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if !h.seen.lock().unwrap().insert(call.replay_key) {
        return StatusCode::OK.into_response();
    }
    // Only a quick, bounded action belongs before Slack's three-second ACK.
    let text = match call.arguments.as_str() {
        "high" => "Reasoning set to high.",
        _ => "Usage: /reasoning high",
    };
    Json(json!({"response_type": "ephemeral", "text": text})).into_response()
}

#[tokio::test]
async fn local_http_fixture_returns_private_result_only_for_first_admitted_delivery() {
    let host = Host {
        connector: Arc::new(
            Slack::new("xoxb-fixture-token", "fixture-secret", "T123", "A456").unwrap(),
        ),
        seen: Arc::default(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/slack/commands", listener.local_addr().unwrap());
    let a = Router::new()
        .route("/slack/commands", post(webhook))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .with_state(host.clone());
    let server = tokio::spawn(async move { axum::serve(listener, a).await.unwrap() });
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        .to_string();
    let raw = "team_id=T123&api_app_id=A456&channel_id=C123&user_id=U456&command=%2Freasoning&text=high&trigger_id=123.456.fixture";
    let mut mac = Hmac::<Sha256>::new_from_slice(b"fixture-secret").unwrap();
    mac.update(format!("v0:{now}:{raw}").as_bytes());
    let signature = format!("v0={:x}", mac.finalize().into_bytes());
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let request = |body: String| {
        client
            .post(&url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("X-Slack-Request-Timestamp", &now)
            .header("X-Slack-Signature", &signature)
            .body(body)
    };
    let accepted = request(raw.into()).send().await.unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);
    assert_eq!(accepted.headers()[CONTENT_TYPE], "application/json");
    let result: Value = accepted.json().await.unwrap();
    assert_eq!(
        result,
        json!({"response_type": "ephemeral", "text": "Reasoning set to high."})
    );
    let repeated = request(raw.into()).send().await.unwrap();
    assert_eq!(repeated.status(), StatusCode::OK);
    assert!(repeated.bytes().await.unwrap().is_empty());
    let forged = request(raw.replace("U456", "U457")).send().await.unwrap();
    assert_eq!(forged.status(), StatusCode::FORBIDDEN);
    assert!(forged.bytes().await.unwrap().is_empty());
    let oversized = request("x".repeat(32 * 1024 + 1)).send().await.unwrap();
    assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(host.seen.lock().unwrap().len(), 1);
    server.abort();
}
