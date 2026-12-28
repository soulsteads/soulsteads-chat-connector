#![cfg(feature = "mattermost")]

use axum::{Json, Router, routing::post};
use serde_json::{Value, json};
use soulsteads_chat_connector::mattermost::{HostPostError, HostPosts};

#[tokio::test]
async fn confirmed_host_post_preserves_the_incumbent_receipt_id_grammar() {
    let app = Router::new().route(
        "/api/v4/posts",
        post(|Json(mut body): Json<Value>| async move {
            body["id"] = json!(match body["message"].as_str() {
                Some("valid") => "Post-1_old",
                Some("malformed") => "post/1",
                _ => unreachable!(),
            });
            body["user_id"] = json!("fixture-bot");
            Json(body)
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let api = HostPosts::new(&base, "fixture");
    let posts = api.confirmed().unwrap();
    let accepted = posts
        .prepare("channel", "root", "valid", "fixture-bot")
        .unwrap()
        .send()
        .await;
    let rejected = posts
        .prepare("channel", "root", "malformed", "fixture-bot")
        .unwrap()
        .send()
        .await;
    assert_eq!(accepted.unwrap(), "Post-1_old");
    assert!(matches!(rejected, Err(HostPostError::MissingId)));
    peer.abort();
}
