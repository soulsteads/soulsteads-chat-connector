#![cfg(feature = "slack-socket-mode")]

use axum::{
    Json, Router,
    http::HeaderMap,
    routing::{get, post},
};
use serde_json::{Value, json};
use soulsteads_chat_connector::slack::SlackWebApi;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, task::JoinHandle, time::timeout};

async fn identify(
    origin: &str,
    token: &str,
    verified: bool,
) -> soulsteads_chat_connector::slack::SlackIdentity {
    SlackWebApi::new(origin, token)
        .unwrap()
        .identify(verified)
        .await
        .unwrap()
}

async fn fixture() -> (String, Arc<AtomicUsize>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let auth_count = count.clone();
    let bot_count = count.clone();
    let router = Router::new()
        .route(
            "/api/auth.test",
            post(move |headers: HeaderMap| {
                let count = auth_count.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    let (user, team, bot) = match headers["authorization"].to_str().unwrap() {
                        "Bearer same-one"
                        | "Bearer same-two"
                        | "Bearer wrong-app"
                        | "Bearer bad-bot-reply" => ("UBOT", "TTEAM", "BBOT"),
                        "Bearer wrong-bot" => ("UBOT", "TTEAM", "BOTHER"),
                        "Bearer wrong-user" => ("UOTHER", "TTEAM", "BBOT"),
                        "Bearer wrong-team" => ("UBOT", "TOTHER", "BBOT"),
                        _ => panic!("unexpected fixture credential"),
                    };
                    Json(json!({"ok":true,"user_id":user,"team_id":team,"bot_id":bot}))
                }
            }),
        )
        .route(
            "/api/bots.info",
            get(move |headers: HeaderMap, uri: axum::http::Uri| {
                let count = bot_count.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    let token = headers["authorization"].to_str().unwrap();
                    let id = if token == "Bearer wrong-bot" {
                        "BOTHER"
                    } else {
                        "BBOT"
                    };
                    assert_eq!(uri.query(), Some(format!("bot={id}").as_str()));
                    let app = if token == "Bearer wrong-app" {
                        "AOTHER"
                    } else {
                        "AAPP"
                    };
                    let response_id = if token == "Bearer bad-bot-reply" {
                        "BOTHER"
                    } else {
                        id
                    };
                    Json::<Value>(json!({"ok":true,"bot":{"id":response_id,"app_id":app}}))
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (origin, count, server)
}

#[tokio::test]
async fn compares_only_verified_installations_without_opening_a_socket() {
    timeout(Duration::from_secs(10), async {
        let (origin, count, server) = fixture().await;
        let (other_origin, other_count, other_server) = fixture().await;
        let old = identify(&origin, "same-one", true).await;
        let rotated = identify(&origin, "same-two", true).await;
        assert!(old.same_verified_installation(&rotated));
        assert!(rotated.same_verified_installation(&old));
        let different_bot = identify(&origin, "wrong-bot", true).await;
        // The previous public projection alone cannot distinguish these two.
        assert_eq!(old.bot_user_id(), different_bot.bot_user_id());
        assert_eq!(old.workspace_id(), different_bot.workspace_id());
        assert_eq!(old.app_id(), different_bot.app_id());
        assert!(!old.same_verified_installation(&different_bot));
        for token in ["wrong-user", "wrong-team", "wrong-app"] {
            assert!(!old.same_verified_installation(&identify(&origin, token, true).await));
        }
        let unverified = identify(&origin, "same-one", false).await;
        assert!(!old.same_verified_installation(&unverified));
        assert!(!unverified.same_verified_installation(&old));
        assert!(!unverified.same_verified_installation(&unverified));
        assert!(
            SlackWebApi::new(&origin, "bad-bot-reply")
                .unwrap()
                .identify(true)
                .await
                .is_err()
        );
        let elsewhere = SlackWebApi::new(&other_origin, "same-one")
            .unwrap()
            .identify(true)
            .await
            .unwrap();
        assert!(!old.same_verified_installation(&elsewhere));
        assert_eq!(count.load(Ordering::SeqCst), 15);
        assert_eq!(other_count.load(Ordering::SeqCst), 2);
        server.abort();
        other_server.abort();
    })
    .await
    .unwrap();
}
