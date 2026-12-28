use super::*;
use crate::test_support::server;

#[tokio::test]
async fn host_bot_api_preserves_raw_poll_order_and_leaves_offset_to_the_caller() {
    let batch = json!([
        {"update_id": 51, "callback_query": {"id": "control"}},
        {"message": {"text": "an update without an ID"}},
        {"update_id": 47, "message": {"text": "ordinary"}}
    ]);
    let (origin, calls) = server(vec![
        (200, "", json!({"result": batch}).to_string()),
        (200, "", json!({"ok": true, "result": []}).to_string()),
    ]);
    let api = BotApi::new(&origin, "123:fixture");
    let first = api.poll_raw(None, 0, true).await.unwrap();
    assert_eq!(first.result, batch);
    assert!(!first.acknowledged);
    let second = api.poll_raw(Some(37), 30, false).await.unwrap();
    assert_eq!(second.result, json!([]));
    assert!(second.acknowledged);
    let calls: Vec<_> = calls.iter().collect();
    assert_eq!(calls.len(), 2);
    assert!(
        calls
            .iter()
            .all(|call| call.request.starts_with("POST /bot123:fixture/getUpdates "))
    );
    assert_eq!(
        calls[0].body,
        json!({"timeout": 0, "allowed_updates": ["message", "callback_query"]})
    );
    assert_eq!(
        calls[1].body,
        json!({"offset": 37, "timeout": 30, "allowed_updates": ["message"]})
    );
}

#[tokio::test]
async fn host_bot_api_approval_preview_distinguishes_refusal_from_ambiguous_write() {
    let missing = "Bad Request: message to be replied not found";
    for (status, envelope, expected) in [
        (
            400,
            json!({"ok":false,"error_code":400,"description":missing}).to_string(),
            Some(ApprovalPreview::MissingParent),
        ),
        (
            400,
            json!({"ok":false,"error_code":400,"description":missing,"result":null}).to_string(),
            None,
        ),
        (
            502,
            json!({"ok":false,"error_code":429,"parameters":{"retry_after":0}}).to_string(),
            None,
        ),
        (
            200,
            json!({"ok":true,"result":{"message_id":41},"parameters":null}).to_string(),
            None,
        ),
        (
            200,
            r#"{"ok":false,"ok":true,"result":{"message_id":41}}"#.into(),
            None,
        ),
        (
            200,
            json!({"ok":true,"result":{"message_id":41}}).to_string(),
            Some(ApprovalPreview::Sent(json!({"message_id":41}))),
        ),
    ] {
        let (origin, calls) = server(vec![(status, "", envelope)]);
        let api = BotApi::new(&origin, "fixture");
        let send = json!({"chat_id": 1, "text": "preview"});
        assert!(
            api.send_approval_preview(&send).await.ok() == expected,
            "unexpected certainty for approval response with status {status}"
        );
        let calls: Vec<_> = calls.iter().collect();
        assert_eq!(calls.len(), 1);
        assert!(
            calls[0]
                .request
                .starts_with("POST /botfixture/sendMessage ")
        );
        assert_eq!(calls[0].body, send);
    }
}

#[tokio::test]
async fn host_bot_api_classifies_only_matching_telegram_refusals() {
    let reason = "Bad Request: message to be replied not found";
    for (status, code, expected) in [
        (400, 400, Some(ApiRejection::ReplyTargetMissing)),
        (502, 400, None),
        (400, 403, None),
    ] {
        let body = json!({"ok":false,"error_code":code,"description":reason});
        let (origin, calls) = server(vec![(status, "", body.to_string())]);
        let api = BotApi::new(&origin, "fixture");
        let error = api
            .request("POST", "sendMessage", json!({"text":"reply"}))
            .await
            .err()
            .expect("expected rejection");
        assert_eq!(error.rejection(), expected);
        assert!(!error.to_string().contains(reason));
        assert_eq!(calls.iter().count(), 1);
    }
}

#[tokio::test]
async fn readiness_only_reads_identity_then_webhook() {
    for (url, expected) in [
        ("", TelegramReadiness::PollingReady),
        (
            "https://example.invalid/private-webhook-fixture",
            TelegramReadiness::ActiveWebhook,
        ),
    ] {
        let (origin, calls) = server(vec![
            (
                200,
                "",
                json!({"ok":true,"result":{"id":10,"is_bot":true,"username":"fixture_bot"}})
                    .to_string(),
            ),
            (200, "", json!({"ok":true,"result":{"url":url}}).to_string()),
        ]);
        let mut bot = Telegram::new("10:fixture").unwrap();
        bot.origin = origin;
        assert_eq!(bot.check_readiness().await, Ok(expected));
        let calls: Vec<_> = calls.iter().collect();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].request.starts_with("POST /bot10:fixture/getMe "));
        assert!(
            calls[1]
                .request
                .starts_with("POST /bot10:fixture/getWebhookInfo ")
        );
        assert_eq!(calls[0].body, json!({}));
        assert_eq!(calls[1].body, json!({}));
    }
}

#[tokio::test]
async fn readiness_stops_before_webhook_on_bad_identity_or_rejection() {
    let cases = [
        (
            200,
            "",
            json!({"ok":true,"result":{"id":11,"is_bot":true}}),
            Error::Authentication,
        ),
        (
            200,
            "",
            json!({"ok":true,"result":{"id":0,"is_bot":true}}),
            Error::Payload,
        ),
        (
            200,
            "",
            json!({"ok":true,"result":{"id":"10","is_bot":true}}),
            Error::Payload,
        ),
        (
            200,
            "",
            json!({"ok":true,"result":{"id":10,"is_bot":false}}),
            Error::Payload,
        ),
        (
            200,
            "",
            json!({"result":{"id":10,"is_bot":true}}),
            Error::Payload,
        ),
        (
            200,
            "",
            json!({"ok":false,"description":"fixture private account detail"}),
            Error::ProviderRejected,
        ),
        (401, "", json!({}), Error::Rejected(401)),
        (
            429,
            "Retry-After: 7\r\n",
            json!({}),
            Error::RateLimited {
                retry_after_seconds: Some(7),
            },
        ),
        (
            302,
            "Location: /redirect-fixture\r\n",
            json!({}),
            Error::Rejected(302),
        ),
    ];
    for (status, headers, body, expected) in cases {
        let (origin, calls) = server(vec![(status, headers, body.to_string())]);
        let mut bot = Telegram::new("10:fixture").unwrap();
        bot.origin = origin;
        assert_eq!(bot.check_readiness().await, Err(expected));
        let calls: Vec<_> = calls.iter().collect();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].request.starts_with("POST /bot10:fixture/getMe "));
    }
}

#[tokio::test]
async fn readiness_refuses_missing_or_unacknowledged_webhook_information() {
    for (webhook, expected) in [
        (json!({"ok":true,"result":{}}), Error::Payload),
        (json!({"ok":true,"result":{"url":null}}), Error::Payload),
        (
            json!({"ok":false,"result":{"url":""}}),
            Error::ProviderRejected,
        ),
        (
            json!({"ok":false,"error_code":429,"parameters":{"retry_after":3}}),
            Error::RateLimited {
                retry_after_seconds: Some(3),
            },
        ),
    ] {
        let (origin, calls) = server(vec![
            (
                200,
                "",
                json!({"ok":true,"result":{"id":10,"is_bot":true}}).to_string(),
            ),
            (200, "", webhook.to_string()),
        ]);
        let mut bot = Telegram::new("10:fixture").unwrap();
        bot.origin = origin;
        assert_eq!(bot.check_readiness().await, Err(expected));
        let calls: Vec<_> = calls.iter().collect();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].request.starts_with("POST /bot10:fixture/getMe "));
        assert!(
            calls[1]
                .request
                .starts_with("POST /bot10:fixture/getWebhookInfo ")
        );
    }
}

#[tokio::test]
async fn readiness_times_out_without_polling_or_retrying() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut bot = Telegram::new("10:fixture").unwrap();
    bot.origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (_socket, _) = listener.accept().await.unwrap();
        // Keep the connection open without a response.
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let result = tokio::time::timeout(Duration::from_secs(10), bot.check_readiness())
        .await
        .expect("readiness must time out before the poller's usual timeout");
    assert_eq!(result, Err(Error::Transport));
    server.abort();
}

#[tokio::test]
async fn readiness_response_body_is_bounded_for_both_requests() {
    let mut identity = json!({"ok":true,"result":{"id":10,"is_bot":true}}).to_string();
    let mut webhook = json!({"ok":true,"result":{"url":""}}).to_string();
    identity.push_str(&" ".repeat(MAX_READINESS_RESPONSE - identity.len()));
    webhook.push_str(&" ".repeat(MAX_READINESS_RESPONSE - webhook.len()));
    for (identity_extra, webhook_extra, expected) in [
        ("", "", Ok(TelegramReadiness::PollingReady)),
        (" ", "", Err(Error::Payload)),
        ("", " ", Err(Error::Payload)),
    ] {
        let mut responses = vec![(200, "", format!("{identity}{identity_extra}"))];
        if identity_extra.is_empty() {
            responses.push((200, "", format!("{webhook}{webhook_extra}")));
        }
        let (origin, calls) = server(responses);
        let mut bot = Telegram::new("10:fixture").unwrap();
        bot.origin = origin;
        assert_eq!(bot.check_readiness().await, expected);
        let calls: Vec<_> = calls.iter().collect();
        assert_eq!(calls.len(), if identity_extra.is_empty() { 2 } else { 1 });
        assert!(calls[0].request.starts_with("POST /bot10:fixture/getMe "));
        if identity_extra.is_empty() {
            assert!(
                calls[1]
                    .request
                    .starts_with("POST /bot10:fixture/getWebhookInfo ")
            );
        }
    }
}

#[tokio::test]
async fn readiness_second_request_cannot_exceed_the_total_deadline() {
    use axum::{Json, Router, routing::post};
    use std::sync::{Arc, Mutex};
    let calls = Arc::new(Mutex::new(Vec::new()));
    let identity_calls = calls.clone();
    let webhook_calls = calls.clone();
    let app = Router::new()
        .route(
            "/bot10:fixture/getMe",
            post(move || async move {
                identity_calls.lock().unwrap().push("getMe");
                tokio::time::sleep(Duration::from_secs(4)).await;
                Json(json!({"ok":true,"result":{"id":10,"is_bot":true}}))
            }),
        )
        .route(
            "/bot10:fixture/getWebhookInfo",
            post(move || async move {
                webhook_calls.lock().unwrap().push("getWebhookInfo");
                tokio::time::sleep(Duration::from_secs(15)).await;
                Json(json!({"ok":true,"result":{"url":""}}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut bot = Telegram::new("10:fixture").unwrap();
    bot.origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let result = tokio::time::timeout(Duration::from_secs(11), bot.check_readiness())
        .await
        .expect("the second request must not get the full eight-second timeout");
    assert_eq!(result, Err(Error::Transport));
    assert_eq!(*calls.lock().unwrap(), vec!["getMe", "getWebhookInfo"]);
    server.abort();
}

#[tokio::test]
async fn poll_and_reply_keep_topic_and_message_and_advance_ignored_updates() {
    use crate::{access::ContextScope, commands::connector_fixture::*};
    let updates = json!({"ok":true,"result":[
        {"update_id":71,"message":{"chat":{"id":-1005},"from":{"id":92,"is_bot":false},
            "message_id":11,"is_topic_message":true,"message_thread_id":8,"text":TEXT}},
        {"update_id":72,"message":{"chat":{"id":-1005},"from":{"id":10,"is_bot":true},
            "message_id":12,"text":"ignore me"}}
    ]});
    let (url, calls) = server(vec![
        (200, "", updates.to_string()),
        (
            200,
            "",
            json!({"ok":true,"result":{"message_id":13}}).to_string(),
        ),
    ]);
    let mut bot = Telegram::new("10:fixture").unwrap();
    bot.origin = url;
    let batch = bot.poll(Some(71), 1).await.unwrap();
    assert_eq!(batch.next_offset, Some(73));
    assert_eq!(batch.messages.len(), 1);
    let incoming = &batch.messages[0];
    assert_eq!(incoming.thread_id(), Some("8"));
    assert_eq!(incoming.sender_id(), "92");
    assert_command(
        incoming,
        Provider::Telegram,
        "-1005",
        ContextScope::Thread("8"),
        "92",
    );
    let another = Telegram::new("11:fixture").unwrap();
    assert_eq!(
        another.reply(incoming, "blocked").await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        bot.reply(incoming, &"😀".repeat(2050)).await,
        Err(Error::TextLimit)
    );
    assert_eq!(
        bot.reply(incoming, "plain <text>")
            .await
            .unwrap()
            .message_id,
        "13"
    );
    let poll = calls.recv().unwrap();
    assert!(poll.request.starts_with("POST /bot10:fixture/getUpdates "));
    assert!(
        !poll
            .headers
            .iter()
            .any(|line| line.to_ascii_lowercase().starts_with("authorization:"))
    );
    assert_eq!(poll.body["offset"], 71);
    assert_eq!(poll.body["allowed_updates"], json!(["message"]));
    let reply = calls.recv().unwrap();
    assert!(
        reply
            .request
            .starts_with("POST /bot10:fixture/sendMessage ")
    );
    assert_eq!(reply.body["chat_id"], -1005);
    assert_eq!(reply.body["message_thread_id"], 8);
    assert_eq!(reply.body["reply_parameters"]["message_id"], 11);
    assert_eq!(
        reply.body["reply_parameters"]["allow_sending_without_reply"],
        false
    );
    assert!(reply.body.get("parse_mode").is_none());
    assert_eq!(reply.body["text"], "plain <text>");
}

#[tokio::test]
async fn generic_response_uses_safe_html_and_keeps_the_forum_topic() {
    use crate::Chat;
    let (origin, calls) = server(vec![(
        200,
        "",
        json!({"ok":true,"result":{"message_id":14}}).to_string(),
    )]);
    let mut telegram = Telegram::new("10:fixture").unwrap();
    telegram.origin = origin;
    let message = telegram
        .message(
            71,
            &json!({"chat":{"id":-1005},"from":{"id":92,"is_bot":false},
        "message_id":11,"is_topic_message":true,"message_thread_id":8,"text":"ping"}),
        )
        .unwrap()
        .unwrap();
    telegram
        .respond_quoted(&message, "**Ready** `BUILD_OK` & <b>raw</b>")
        .await
        .unwrap();
    let call = calls.recv().unwrap();
    assert_eq!(call.body["chat_id"], -1005);
    assert_eq!(call.body["message_thread_id"], 8);
    assert_eq!(call.body["reply_parameters"]["message_id"], 11);
    assert_eq!(call.body["parse_mode"], "HTML");
    let text = call.body["text"].as_str().unwrap();
    assert!(text.starts_with("<b>Ready</b> <code>BUILD_OK</code>"));
    assert!(text.contains("&lt;b&gt;raw&lt;/b&gt;"));
}

const FIXTURE_KEY: [u8; 32] = [78; 32];

#[tokio::test]
async fn persisted_reply_survives_process_restart_and_keeps_exact_route() {
    use std::{io::Write, process::Command, time::SystemTime};

    let (url, calls) = server(vec![
        (
            200,
            "",
            json!({"ok":true,"result":[
                {"update_id":71,"message":{"chat":{"id":-1005},"from":{"id":92,"is_bot":false},
                    "message_id":11,"is_topic_message":true,"message_thread_id":8,
                    "text":"private fixture message"}}
            ]})
            .to_string(),
        ),
        (
            200,
            "",
            json!({"ok":true,"result":{"message_id":14}}).to_string(),
        ),
        (
            200,
            "",
            json!({"ok":true,"result":{"message_id":15}}).to_string(),
        ),
    ]);
    let mut bot = Telegram::new("10:fixture-token").unwrap();
    bot.origin = url.clone();
    let batch = bot.poll(None, 0).await.unwrap();
    let event = &batch.messages[0];
    let sealed = bot.seal_reply(event, &FIXTURE_KEY).unwrap();
    // No requests are made for invalid handles, even with a real fixture
    // listening. Only the worker’s two deliberate fixture sends go out.
    assert!(!sealed.contains("fixture-token") && !sealed.contains(event.text()));
    let mut other = Telegram::new("20:other-token").unwrap();
    other.origin = url.clone();
    assert_eq!(
        other.seal_reply(event, &FIXTURE_KEY),
        Err(Error::WrongDestination)
    );
    assert_eq!(
        other.reply_to_sealed(&sealed, &FIXTURE_KEY, "pong").await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        bot.reply_to_sealed(&sealed, &[3; 32], "pong").await,
        Err(Error::Authentication)
    );
    assert_eq!(
        bot.reply_to_sealed(&sealed.replace("-1005", "-1006"), &FIXTURE_KEY, "pong")
            .await,
        Err(Error::Authentication)
    );
    assert_eq!(
        bot.reply_to_sealed(&"x".repeat(1024), &FIXTURE_KEY, "pong")
            .await,
        Err(Error::Authentication)
    );

    drop(batch);
    drop(bot);
    let path = std::env::temp_dir().join(format!(
        "soulsteads-chat-deferred-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .unwrap();
    file.write_all(sealed.as_bytes()).unwrap();
    file.sync_all().unwrap();
    drop(file);
    for mode in ["plain", "formatted"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "telegram::tests::deferred_fixture_worker",
            ])
            .env("CHAT_TEST_REPLY_FILE", &path)
            .env("CHAT_TEST_REPLY_ORIGIN", &url)
            .env("CHAT_TEST_REPLY_MODE", mode)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
    std::fs::remove_file(&path).unwrap();

    assert!(calls.recv().unwrap().request.contains("getUpdates"));
    let sent = calls.recv().unwrap();
    assert!(
        sent.request
            .starts_with("POST /bot10:rotated-token/sendMessage ")
    );
    assert_eq!(
        sent.body,
        json!({
            "chat_id":-1005, "message_thread_id":8, "text":"pong after restart",
            "reply_parameters":{"message_id":11,"allow_sending_without_reply":false},
            "link_preview_options":{"is_disabled":true}
        })
    );
    let rich = calls.recv().unwrap();
    assert!(
        rich.request
            .starts_with("POST /bot10:rotated-token/sendMessage ")
    );
    assert_eq!(
        rich.body,
        json!({
            "chat_id":-1005, "message_thread_id":8,
            "text":"<b>Ready</b> <code>BUILD_OK</code> &amp; &lt;b&gt;raw&lt;/b&gt;",
            "parse_mode":"HTML",
            "reply_parameters":{"message_id":11,"allow_sending_without_reply":false},
            "link_preview_options":{"is_disabled":true}
        })
    );
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
#[ignore = "helper run by the restart integration test"]
async fn deferred_fixture_worker() {
    let path = std::env::var_os("CHAT_TEST_REPLY_FILE").expect("restart test must set file");
    let origin = std::env::var("CHAT_TEST_REPLY_ORIGIN").expect("restart test must set origin");
    assert!(origin.starts_with("http://127.0.0.1:"));
    let sealed = std::fs::read_to_string(path).unwrap();
    let mut fresh = Telegram::new("10:rotated-token").unwrap();
    fresh.origin = origin;
    match std::env::var("CHAT_TEST_REPLY_MODE").unwrap().as_str() {
        "plain" => assert_eq!(
            fresh
                .reply_to_sealed(&sealed, &FIXTURE_KEY, "pong after restart")
                .await
                .unwrap()
                .message_id,
            "14"
        ),
        "formatted" => assert_eq!(
            fresh
                .respond_to_sealed(&sealed, &FIXTURE_KEY, "**Ready** `BUILD_OK` & <b>raw</b>")
                .await
                .unwrap()
                .message_id,
            "15"
        ),
        _ => panic!("unknown fixture mode"),
    }
}

#[tokio::test]
async fn rate_limit_reads_bounded_body_without_retrying() {
    let rate = json!({"ok":false,"error_code":429,"parameters":{"retry_after":7}}).to_string();
    let (url, calls) = server(vec![
        (429, "", rate.clone()),
        (429, "Retry-After: 9\r\n", rate.clone()),
        (429, "Retry-After: invalid\r\n", rate.clone()),
        (200, "", rate),
        (429, "", "not JSON".into()),
        (
            429,
            "",
            json!({"parameters":{"retry_after":-1}}).to_string(),
        ),
        (
            429,
            "",
            json!({"parameters":{"retry_after":7},"padding":"x".repeat(8192)}).to_string(),
        ),
    ]);
    let mut bot = Telegram::new("10:fixture").unwrap();
    bot.origin = url;
    for delay in [Some(7), Some(9), Some(7), Some(7), None, None, None] {
        assert_eq!(
            bot.poll(None, 1).await.unwrap_err(),
            Error::RateLimited {
                retry_after_seconds: delay
            }
        );
    }
    assert_eq!(calls.iter().count(), 7);
}

#[tokio::test]
async fn multipart_keeps_topic_unicode_and_confirmed_receipts() {
    use crate::{AgentEvent, ToolDisplay, Turn};
    let updates = json!({"ok":true,"result":[{"update_id":71,"message":{
        "chat":{"id":-1005},"from":{"id":92,"is_bot":false},
        "message_id":11,"is_topic_message":true,"message_thread_id":8,"text":"request"}}]});
    let (url, calls) = server(vec![
        (200, "", updates.to_string()),
        (
            200,
            "",
            json!({"ok":true,"result":{"message_id":13}}).to_string(),
        ),
        (
            200,
            "",
            json!({"ok":true,"result":{"message_id":14}}).to_string(),
        ),
    ]);
    let mut bot = Telegram::new("10:fixture").unwrap();
    bot.origin = url;
    let batch = bot.poll(None, 1).await.unwrap();
    let mut turn = Turn::new(&bot, &batch.messages[0], ToolDisplay::default());
    let prefix = "a".repeat(4095);
    turn.handle(AgentEvent::TextDelta(&prefix)).await.unwrap();
    turn.handle(AgentEvent::TextDelta("😀")).await.unwrap();
    turn.finish_in_parts("").await.unwrap();
    assert_eq!(
        turn.part_receipts()
            .iter()
            .map(|r| r.message_id.as_str())
            .collect::<Vec<_>>(),
        ["13", "14"]
    );
    assert!(matches!(
        turn.handle(AgentEvent::Final("again")).await,
        Err(Error::TurnClosed)
    ));
    let sends: Vec<_> = calls.iter().skip(1).collect();
    assert_eq!(sends.len(), 2);
    for request in &sends {
        assert!(request.request.contains("sendMessage"));
        assert_eq!(request.body["chat_id"], -1005);
        assert_eq!(request.body["message_thread_id"], 8);
        assert_eq!(request.body["reply_parameters"]["message_id"], 11);
    }
    assert_eq!(sends[0].body["text"], prefix);
    assert_eq!(sends[1].body["text"], "😀");
}

#[tokio::test]
async fn multipart_stops_after_unconfirmed_second_send_and_retains_first_receipt() {
    use crate::{ToolDisplay, Turn};
    let updates = json!({"ok":true,"result":[{"update_id":71,"message":{
        "chat":{"id":-1005},"from":{"id":92,"is_bot":false},"message_id":11,"text":"request"}}]});
    let (url, calls) = server(vec![
        (200, "", updates.to_string()),
        (
            200,
            "",
            json!({"ok":true,"result":{"message_id":13}}).to_string(),
        ),
        (200, "", "{".into()),
    ]);
    let mut bot = Telegram::new("10:fixture").unwrap();
    bot.origin = url;
    let batch = bot.poll(None, 1).await.unwrap();
    let mut turn = Turn::new(&bot, &batch.messages[0], ToolDisplay::default());
    let text = ["a".repeat(2600), "b".repeat(2600), "c".repeat(2600)].join("\n\n");
    assert!(matches!(
        turn.finish_in_parts(&text).await,
        Err(Error::Payload)
    ));
    assert_eq!(
        turn.part_receipts(),
        &[Receipt {
            message_id: "13".into()
        }]
    );
    assert!(matches!(
        turn.finish_in_parts(&text).await,
        Err(Error::TurnClosed)
    ));
    let sends: Vec<_> = calls.iter().skip(1).collect();
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[0].body["text"], "a".repeat(2600));
    assert_eq!(sends[1].body["text"], "b".repeat(2600));
}

#[tokio::test]
async fn does_not_retry_or_expose_token_in_rate_limit_and_redirect_errors() {
    let (url, calls) = server(vec![
        (429, "Retry-After: 7\r\n", "{}".into()),
        (
            302,
            "Location: https://invalid.example/credential\r\n",
            "{}".into(),
        ),
    ]);
    let mut bot = Telegram::new("10:fixture").unwrap();
    bot.origin = url;
    assert_eq!(
        bot.poll(None, 1).await.unwrap_err(),
        Error::RateLimited {
            retry_after_seconds: Some(7)
        }
    );
    let error = bot.poll(None, 1).await.unwrap_err();
    assert_eq!(error, Error::Rejected(302));
    assert!(!format!("{error:?} {error}").contains("fixture"));
    assert_eq!(calls.iter().count(), 2);
}

#[tokio::test]
async fn typing_targets_original_topic_and_does_not_retry_on_throttle() {
    use crate::{Typing, TypingOutcome};
    let (url, calls) = server(vec![
        (200, "", json!({"ok":true,"result":true}).to_string()),
        (429, "Retry-After: 7\r\n", "{}".into()),
    ]);
    let mut bot = Telegram::new("10:fixture").unwrap();
    bot.origin = url.clone();
    let mut other = Telegram::new("20:fixture").unwrap();
    other.origin = url;
    let event = bot
        .message(
            1,
            &json!({"chat":{"id":-1005},"from":{"id":92,"is_bot":false},
        "message_id":11,"is_topic_message":true,"message_thread_id":8,"text":"ping"}),
        )
        .unwrap()
        .unwrap();
    assert_eq!(other.typing(&event).await, Err(Error::WrongDestination));
    assert_eq!(bot.typing(&event).await, Ok(TypingOutcome::Sent));
    let plain = bot
        .message(
            2,
            &json!({"chat":{"id":92},"from":{"id":92,"is_bot":false},
        "message_id":12,"text":"ping"}),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        bot.typing(&plain).await,
        Err(Error::RateLimited {
            retry_after_seconds: Some(7)
        })
    );
    let first = calls.recv().unwrap();
    assert!(
        first
            .request
            .starts_with("POST /bot10:fixture/sendChatAction ")
    );
    assert_eq!(
        first.body,
        json!({"chat_id": -1005,"action":"typing","message_thread_id":8})
    );
    let second = calls.recv().unwrap();
    assert_eq!(second.body, json!({"chat_id": 92,"action":"typing"}));
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn edits_only_the_posted_telegram_reply_without_reposting() {
    let (origin, calls) = server(vec![
        (
            200,
            "",
            json!({"ok":true,"result":{"message_id":13,"chat":{"id":-1005}}}).to_string(),
        ),
        (429, "Retry-After: 7\r\n", "{}".into()),
    ]);
    let mut bot = Telegram::new("10:fixture").unwrap();
    bot.origin = origin.clone();
    let mut other_bot = Telegram::new("20:fixture").unwrap();
    other_bot.origin = origin;
    let source = |chat, topic| {
        json!({
            "chat":{"id":chat}, "from":{"id":92,"is_bot":false},
            "message_id":11,"is_topic_message":true,"message_thread_id":topic,"text":"ping"
        })
    };
    let to = bot.message(71, &source(-1005, 8)).unwrap().unwrap();
    let wrong_topic = bot.message(72, &source(-1005, 9)).unwrap().unwrap();
    let other_chat = bot.message(73, &source(-1006, 8)).unwrap().unwrap();
    let posted = crate::PostedReply::new(
        &to,
        Receipt {
            message_id: "13".into(),
        },
    );
    let text = crate::format::render(Provider::Telegram, "**Complete** `BUILD_OK`");
    assert!(bot.supports_edits());
    for wrong in [&wrong_topic, &other_chat] {
        assert_eq!(
            bot.edit_formatted(wrong, &posted, &text).await,
            Err(Error::WrongDestination)
        );
    }
    assert_eq!(
        other_bot.edit_formatted(&to, &posted, &text).await,
        Err(Error::WrongDestination)
    );
    let formatted_for_slack = crate::format::render(Provider::Slack, "wrong");
    assert_eq!(
        bot.edit_formatted(&to, &posted, &formatted_for_slack).await,
        Err(Error::WrongDestination)
    );
    bot.edit_formatted(&to, &posted, &text).await.unwrap();
    assert_eq!(
        bot.edit_formatted(&to, &posted, &text).await,
        Err(Error::RateLimited {
            retry_after_seconds: Some(7)
        })
    );
    for call in calls.iter() {
        assert!(
            call.request
                .starts_with("POST /bot10:fixture/editMessageText ")
        );
        assert_eq!(
            call.body,
            json!({
                "chat_id": -1005, "message_id": 13,
                "text": "<b>Complete</b> <code>BUILD_OK</code>", "parse_mode":"HTML",
                "link_preview_options":{"is_disabled":true}
            })
        );
    }
}
