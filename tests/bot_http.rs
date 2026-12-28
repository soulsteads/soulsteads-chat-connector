#![cfg(feature = "bot-http")]

use axum::{Router, body::Body, extract::Request, response::Response, routing::any};
use serde_json::{Value, json};
use soulsteads_chat_connector::bot_http::{BotHttp, Platform};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

async fn refusal_peer(
    status: u16,
    refusals: usize,
) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let app = Router::new().fallback(any(move || {
        let attempt = seen.fetch_add(1, Ordering::SeqCst);
        async move {
            let (status, body) = if attempt < refusals {
                (
                    status,
                    json!({"ok":false,"error_code":429,"parameters":{"retry_after":0}}),
                )
            } else {
                (200, json!({"ok":true,"result":{"message_id":17}}))
            };
            Response::builder()
                .status(status)
                .body(Body::from(body.to_string()))
                .unwrap()
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (origin, calls, task)
}

fn opting_in(origin: &str) -> BotHttp<'_> {
    use soulsteads_chat_connector::bot_http::RateLimitRetry;
    BotHttp::new(Platform::Telegram, origin, "123:fake").with_rate_limit_retry(RateLimitRetry::new(
        1,
        |hint| {
            assert_eq!(hint, Some(0.0));
            Duration::ZERO
        },
    ))
}

#[tokio::test]
async fn ambiguous_server_failure_does_not_replay_a_send() {
    let (origin, calls, task) = refusal_peer(502, 1).await;
    let reply = BotHttp::new(Platform::Telegram, &origin, "123:fake")
        .json("POST", "sendMessage", json!({"chat_id":1,"text":"hello"}))
        .await;
    task.abort();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(reply.unwrap().status, 502);
}

#[tokio::test]
async fn default_rate_limit_does_not_replay_a_send() {
    for status in [429, 200] {
        let (origin, calls, task) = refusal_peer(status, 1).await;
        let reply = BotHttp::new(Platform::Telegram, &origin, "123:fake")
            .json("POST", "sendMessage", json!({"chat_id":1,"text":"hello"}))
            .await;
        task.abort();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let reply = reply.unwrap();
        assert_eq!(reply.status, status);
        assert_eq!(reply.body["ok"], false);
    }
}

#[tokio::test]
async fn opting_in_retries_telegram_success_status_with_definite_throttle_on_send() {
    let (origin, calls, task) = refusal_peer(200, 1).await;
    let reply = opting_in(&origin)
        .json("POST", "sendMessage", json!({"chat_id":1,"text":"hello"}))
        .await;
    task.abort();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(reply.unwrap().body["result"]["message_id"], 17);
}

#[tokio::test]
async fn opting_in_retries_telegram_success_status_with_definite_throttle_on_upload() {
    let (origin, calls, task) = refusal_peer(200, 1).await;
    let reply = opting_in(&origin)
        .multipart(
            "sendDocument",
            "document",
            "sample.txt",
            None,
            b"example".to_vec(),
            &[],
        )
        .await;
    task.abort();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(reply.unwrap()["result"]["message_id"], 17);
}

#[tokio::test]
async fn opting_in_does_not_replay_an_ambiguous_send() {
    let (origin, calls, task) = refusal_peer(502, 1).await;
    let reply = opting_in(&origin)
        .json("POST", "sendMessage", json!({"chat_id":1,"text":"hello"}))
        .await;
    task.abort();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(reply.unwrap().status, 502);
}

#[tokio::test]
async fn opting_in_does_not_replay_an_ambiguous_upload() {
    let (origin, calls, task) = refusal_peer(502, 1).await;
    let reply = opting_in(&origin)
        .multipart(
            "sendDocument",
            "document",
            "sample.txt",
            None,
            b"example".to_vec(),
            &[],
        )
        .await;
    task.abort();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(reply.unwrap_err().to_string(), "Upload rejected");
}

#[tokio::test]
async fn default_rate_limit_does_not_replay_an_upload() {
    for status in [429, 200] {
        let (origin, calls, task) = refusal_peer(status, 1).await;
        let reply = BotHttp::new(Platform::Telegram, &origin, "123:fake")
            .multipart(
                "sendDocument",
                "document",
                "sample.txt",
                None,
                b"example".to_vec(),
                &[],
            )
            .await;
        task.abort();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(reply.unwrap_err().to_string(), "Upload rejected");
    }
}

#[tokio::test]
async fn opting_in_obeys_the_configured_upload_retry_budget() {
    let (origin, calls, task) = refusal_peer(429, 3).await;
    let reply = opting_in(&origin)
        .multipart(
            "sendDocument",
            "document",
            "sample.txt",
            None,
            b"example".to_vec(),
            &[],
        )
        .await;
    task.abort();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        reply.unwrap_err().to_string(),
        "Upload rate-limit retries exhausted"
    );
}

#[tokio::test]
async fn prepared_post_remains_single_attempt_with_opt_in() {
    let (origin, calls, task) = refusal_peer(429, 1).await;
    let reply = opting_in(&origin)
        .single_posts(Duration::from_secs(2))
        .unwrap()
        .prepare("sendMessage", &json!({"chat_id":1,"text":"hello"}))
        .unwrap()
        .send()
        .await
        .unwrap();
    task.abort();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(reply.status(), 429);
}

#[tokio::test]
async fn telegram_api_retries_only_confirmed_rate_limits_and_does_not_follow_redirects() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let app = Router::new().fallback(any(move |request: Request| {
        let seen = seen.clone();
        async move {
            let path = request.uri().path().to_owned();
            assert!(!request.headers().contains_key("authorization"));
            let mut seen = seen.lock().unwrap();
            seen.push(path.clone());
            match path.as_str() {
                "/fixture/bot123:fake/sendMessage" if seen.len() == 1 => Response::builder()
                    .status(429)
                    .header("retry-after", "0")
                    .body(Body::from("not a JSON envelope"))
                    .unwrap(),
                "/fixture/bot123:fake/sendMessage" => Response::new(Body::from(
                    json!({"ok": true, "result": {"message_id": 17}}).to_string(),
                )),
                "/fixture/bot123:fake/getMe" => Response::builder()
                    .status(307)
                    .header("location", "/unexpected")
                    .body(Body::empty())
                    .unwrap(),
                _ => panic!("unexpected request"),
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/fixture", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let api = opting_in(&origin);
    let reply = api
        .json(
            "POST",
            "sendMessage",
            json!({"chat_id": 1, "text": "hello"}),
        )
        .await
        .unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body["result"]["message_id"], 17);
    let redirect = api.json("POST", "getMe", Value::Null).await.unwrap();
    assert_eq!(redirect.status, 307);
    assert!(redirect.body.is_null());
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        [
            "/fixture/bot123:fake/sendMessage",
            "/fixture/bot123:fake/sendMessage",
            "/fixture/bot123:fake/getMe",
        ]
    );
    task.abort();
}
