#![cfg(feature = "slack-socket-mode")]

use axum::{Json, Router, http::HeaderMap, routing::post};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use soulsteads_chat_connector::slack::{
    SlackHostFrame, SlackWebApi, decode_host_message, slack_host_menu_block_id,
};
use std::time::Duration;
use tokio::{net::TcpListener, sync::oneshot, time::timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};

#[test]
fn message_decoder_preserves_provider_coordinates_without_inferring_a_thread() {
    let mut frame = json!({"type":"events_api","payload":{
        "type":"event_callback","team_id":"TTEAM","event":{
            "type":"message","user":"UOWNER","channel":"CROOM","channel_type":"channel",
            "ts":"42.000001","text":"hello"
        }
    }});
    for thread_ts in [None, Some("42.000001"), Some("41.000002")] {
        if let Some(ts) = thread_ts {
            frame["payload"]["event"]["thread_ts"] = json!(ts);
        }
        let decoded = decode_host_message("TTEAM", "UBOT", &frame).unwrap();
        assert_eq!(decoded.team_id, "TTEAM");
        assert_eq!(decoded.channel, "CROOM");
        assert_eq!(decoded.channel_type.as_deref(), Some("channel"));
        assert_eq!(decoded.ts, "42.000001");
        assert_eq!(decoded.thread_ts.as_deref(), thread_ts);
    }
}

#[tokio::test]
async fn typed_rich_text_reaches_post_and_update_with_identical_literal_blocks() {
    use soulsteads_chat_connector::slack::{
        SlackRenderedMessage, SlackRichTextBlock, SlackRichTextSection, SlackRichTextSpan,
    };

    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", http.local_addr().unwrap());
    let (sent, mut received) = tokio::sync::mpsc::channel(4);
    let app = Router::new().route(
        "/api/{method}",
        post(
            move |axum::extract::Path(method): axum::extract::Path<String>,
                  Json(body): Json<Value>| {
                let sent = sent.clone();
                async move {
                    sent.send((method, body)).await.unwrap();
                    Json(json!({"ok":true,"ts":"43.000001"}))
                }
            },
        ),
    );
    let server = tokio::spawn(async move { axum::serve(http, app).await.unwrap() });
    let api = SlackWebApi::new(&origin, "bot-fixture").unwrap();

    let literal = "  雪 <@UOTHER> & `🧪`\n\tindent\n";
    let blocks = [
        SlackRichTextBlock::row(vec![
            SlackRichTextSpan::Plain("Current: ".into()),
            SlackRichTextSpan::Bold("Shell — running".into()),
            SlackRichTextSpan::Plain("\n".into()),
            SlackRichTextSpan::Code(literal.into()),
        ]),
        SlackRichTextBlock(vec![
            SlackRichTextSection::Inline(vec![SlackRichTextSpan::Plain("Output".into())]),
            SlackRichTextSection::Preformatted(literal.into()),
        ]),
    ];
    let text = "Shell &lt;@UOTHER&gt; &amp; 🧪";
    let content = || SlackRenderedMessage::rich_text(text, Some(&blocks));
    let ts = api.post("CROOM", "42.000001", content()).await.unwrap();
    assert_eq!(ts, "43.000001");
    api.update("CROOM", &ts, content()).await.unwrap();
    api.update("CROOM", &ts, SlackRenderedMessage::rich_text(text, None))
        .await
        .unwrap();
    let expected = json!([
        {"type":"rich_text","elements":[{"type":"rich_text_section","elements":[
            {"type":"text","text":"Current: "},
            {"type":"text","text":"Shell — running","style":{"bold":true}},
            {"type":"text","text":"\n"},
            {"type":"text","text":literal,"style":{"code":true}}
        ]}]},
        {"type":"rich_text","elements":[
            {"type":"rich_text_section","elements":[{"type":"text","text":"Output"}]},
            {"type":"rich_text_preformatted","elements":[{"type":"text","text":literal}]}
        ]}
    ]);
    for (method, body) in [
        (
            "chat.postMessage",
            json!({"channel":"CROOM","thread_ts":"42.000001","text":text,
            "parse":"none","mrkdwn":false,"unfurl_links":false,"unfurl_media":false,"blocks":expected}),
        ),
        (
            "chat.update",
            json!({"channel":"CROOM","ts":ts,"text":text,
            "parse":"none","mrkdwn":false,"blocks":expected}),
        ),
        (
            "chat.update",
            json!({"channel":"CROOM","ts":ts,"text":text,
            "parse":"none","mrkdwn":false,"blocks":null}),
        ),
    ] {
        assert_eq!(received.try_recv().unwrap(), (method.to_owned(), body));
    }
    assert!(received.try_recv().is_err());
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn verified_socket_binds_app_and_acks_only_after_host_acceptance() {
    timeout(Duration::from_secs(6), async {
        let ws = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/link/?ticket=fixture", ws.local_addr().unwrap());
        let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", http.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(http, Router::new()
                .route("/api/auth.test", post(|headers: HeaderMap| async move {
                    assert_eq!(headers["authorization"], "Bearer bot-fixture");
                    Json(json!({"ok":true,"user_id":"UBOT","team_id":"TTEAM","bot_id":"BBOT"}))
                }))
                .route("/api/bots.info", axum::routing::get(|uri: axum::http::Uri| async move {
                    assert_eq!(uri.query(), Some("bot=BBOT"));
                    Json(json!({"ok":true,"bot":{"id":"BBOT","app_id":"AAPP"}}))
                }))
                .route("/api/apps.connections.open", post(move |headers: HeaderMap| {
                    let url = url.clone();
                    async move {
                        assert_eq!(headers["authorization"], "Bearer app-fixture");
                        Json(json!({"ok":true,"url":url}))
                    }
                }))).await.unwrap()
        });
        let (read, received) = oneshot::channel();
        let (withheld, no_ack) = oneshot::channel();
        let peer = tokio::spawn(async move {
            let mut wire = accept_async(ws.accept().await.unwrap().0).await.unwrap();
            let message = |id: &str, app: &str| {
                json!({"type":"events_api","envelope_id":id,"payload":{
                    "type":"event_callback","team_id":"TTEAM","api_app_id":app,
                    "event":{"type":"app_mention","user":"UOWNER","channel":"CROOM",
                        "ts":"42.000001","text":"<@UBOT> ask <@UOTHER> &amp; check"}
                }})
            };
            let text = |frame: Value| Message::Text(frame.to_string().into());
            for frame in [
                text(message("pre-hello", "AAPP")),
                text(json!({"type":"hello","connection_info":{"app_id":"AAPP"}})),
                Message::Ping(b"fixture-ping".as_slice().into()),
                text(message("wrong-app", "AOTHER")),
                text(message("overload", "AAPP")),
                text(message("accepted", "AAPP")),
            ] {
                wire.send(frame).await.unwrap();
            }
            let pong = wire.next().await.unwrap().unwrap();
            assert!(
                matches!(pong, Message::Pong(payload) if payload == b"fixture-ping".as_slice())
            );
            received.await.unwrap();
            assert!(
                timeout(Duration::from_millis(100), wire.next())
                    .await
                    .is_err()
            );
            withheld.send(()).unwrap();
            let ack = wire.next().await.unwrap().unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(ack.to_text().unwrap()).unwrap(),
                json!({"envelope_id":"accepted"})
            );
            wire.send(text(json!({"type":"interactive","envelope_id":"choice","payload":{
                "type":"block_actions","api_app_id":"AAPP","team":{"id":"TTEAM"},
                "channel":{"id":"CROOM"},"user":{"id":"UOWNER"},
                "container":{"type":"message","is_ephemeral":true,"channel_id":"CROOM",
                             "message_ts":"43.000001","thread_ts":"42.000001"},
                "actions":[{"type":"static_select","action_id":"choose","block_id":format!("host-specific:42.000001:{}", "a".repeat(32)),
                            "selected_option":{"value":"fixture:handle"}}]
            }}))).await.unwrap();
            for (channel, thread, supplied_thread, action_id) in [
                ("CROOM", "42.000001", Some("42.000001"), "approval:handle:fixture"),
                ("DROOM", "", None, "approval:handle:fixture"),
                ("CROOM", "", None, "approval:handle:fixture"),
                ("DROOM", "", Some("42.000001"), "approval:handle:fixture"),
                ("DROOM", "", None, "approval:handle:other"),
            ] {
                let mut callback = json!({"type":"interactive","envelope_id":"button","payload":{
                    "type":"block_actions","api_app_id":"AAPP","team":{"id":"TTEAM"},
                    "channel":{"id":channel},"user":{"id":"UOWNER"},
                    "container":{"type":"message","is_ephemeral":true,"channel_id":channel,"message_ts":"43.000001"},
                    "actions":[{"type":"button","action_id":action_id,"value":"handle:fixture",
                        "block_id":format!("approval:{thread}:{}", "a".repeat(32))}]
                }});
                if let Some(supplied_thread) = supplied_thread {
                    callback["payload"]["container"]["thread_ts"] = json!(supplied_thread);
                }
                wire.send(text(callback)).await.unwrap();
            }
            wire.close(None).await.unwrap();
            let mut second = accept_async(ws.accept().await.unwrap().0).await.unwrap();
            second
                .send(Message::Text(
                    json!({"type":"hello","connection_info":{"app_id":"AOTHER"}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
        });
        let api = SlackWebApi::new(&origin, "bot-fixture").unwrap();
        let identity = api.identify(true).await.unwrap();
        let mut socket = api
            .connect_host_socket("app-fixture", &identity)
            .await
            .unwrap();
        assert!(matches!(
            socket.next().await.unwrap(),
            SlackHostFrame::Hello
        ));
        let mut active_ticks = 0;
        let SlackHostFrame::Delivery(overload) = socket
            .next_with_activity(|| active_ticks += 1)
            .await
            .unwrap()
        else {
            panic!("missing overloaded delivery")
        };
        assert_eq!(
            active_ticks, 3,
            "ping, wrong app and delivery each keep the socket current"
        );
        drop(overload);
        let SlackHostFrame::Delivery(accepted) = socket.next().await.unwrap() else {
            panic!("missing accepted delivery")
        };
        let message = accepted.message().unwrap();
        assert_eq!(message.team_id, "TTEAM");
        assert_eq!(message.channel, "CROOM");
        assert_eq!(message.ts, "42.000001");
        assert_eq!(message.channel_type, None);
        assert_eq!(message.thread_ts, None);
        assert_eq!(message.text, "ask <@UOTHER> & check");
        read.send(()).unwrap();
        no_ack.await.unwrap();
        socket.acknowledge(accepted, None).await.unwrap();
        let SlackHostFrame::Delivery(choice) = socket.next().await.unwrap() else {
            panic!("missing select delivery");
        };
        assert!(choice.menu_choice("choose", "host-specific:", "fixture:").is_some());
        for expected in [Some(("CROOM", "42.000001")), Some(("DROOM", "")), None, None, None] {
            let SlackHostFrame::Delivery(delivery) = socket.next().await.unwrap() else {
                panic!("missing button delivery")
            };
            let choice = delivery.button_choice("approval", "approval:", "handle:");
            assert_eq!(choice.as_ref().map(|choice| (choice.channel.as_str(), choice.thread.as_str())), expected);
            if let Some(choice) = choice {
                assert_eq!(choice.user, "UOWNER");
                assert_eq!(choice.message, "43.000001");
                assert_eq!(choice.handle, "handle:fixture");
                assert_eq!(choice.installation, "TTEAM:AAPP:UBOT");
            }
        }
        assert!(matches!(
            socket.next().await.unwrap(),
            SlackHostFrame::Disconnected
        ));
        let mut reconnect = api
            .connect_host_socket("app-fixture", &identity)
            .await
            .unwrap();
        let Err(error) = reconnect.next().await else {
            panic!("unpaired hello was accepted")
        };
        assert!(error.is_terminal_credential_error());
        peer.await.unwrap();
        server.abort();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn private_buttons_require_provider_receipt_and_preserve_thread_scope() {
    use soulsteads_chat_connector::slack::SlackButtonMenu;

    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", http.local_addr().unwrap());
    let (sent, mut received) = tokio::sync::mpsc::channel(4);
    let app = Router::new().route(
        "/api/chat.postEphemeral",
        post(move |Json(body): Json<Value>| {
            let sent = sent.clone();
            async move {
                let provide_receipt = body["channel"] != "DNORECEIPT";
                sent.send(body).await.unwrap();
                Json(if provide_receipt {
                    json!({"ok":true,"message_ts":"43.001000"})
                } else {
                    json!({"ok":true})
                })
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(http, app).await.unwrap() });
    let api = SlackWebApi::new(&origin, "bot-fixture").unwrap();
    let menu = || SlackButtonMenu {
        block_id: "approval-block",
        action_prefix: "approval",
        options: &[("Allow once", "handle:a"), ("Deny", "handle:d")],
    };
    assert!(
        api.post_ephemeral_buttons("CROOM", "", "UOWNER", "Review", menu())
            .await
            .is_err()
    );
    for (channel, thread) in [("CROOM", "42.000001"), ("DROOM", ""), ("DNORECEIPT", "")] {
        let receipt = api
            .post_ephemeral_buttons(channel, thread, "UOWNER", "Review\n<@LITERAL>", menu())
            .await;
        assert_eq!(
            receipt.ok().as_deref(),
            (channel != "DNORECEIPT").then_some("43.001000")
        );
        let body = received.try_recv().unwrap();
        assert_eq!(body["channel"], channel);
        assert_eq!(body["user"], "UOWNER");
        assert_eq!(body["text"], "Review\n&lt;@LITERAL&gt;");
        assert_eq!(
            body["thread_ts"].as_str(),
            (!thread.is_empty()).then_some(thread)
        );
        assert_eq!(
            body["blocks"],
            json!([
                {"type":"section","text":{"type":"plain_text","text":"Review\n<@LITERAL>"}},
                {"type":"actions","block_id":"approval-block","elements":[
                    {"type":"button","action_id":"approval:handle:a","value":"handle:a","text":{"type":"plain_text","text":"Allow once"}},
                    {"type":"button","action_id":"approval:handle:d","value":"handle:d","text":{"type":"plain_text","text":"Deny"}}
                ]}
            ])
        );
    }
    assert!(received.try_recv().is_err());
    server.abort();
}

#[tokio::test]
async fn socket_files_share_the_streamed_byte_budget_and_stay_bound_to_the_bot() {
    timeout(Duration::from_secs(6), async {
        let ws = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socket_url = format!("ws://{}", ws.local_addr().unwrap());
        let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", http.local_addr().unwrap());
        let downloads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = downloads.clone();
        let server = tokio::spawn(async move {
            axum::serve(http, Router::new()
                .route("/api/auth.test", post(|| async { Json(json!({"ok":true,"user_id":"UBOT","team_id":"TTEAM"})) }))
                .route("/api/apps.connections.open", post(move || {
                    let url = socket_url.clone();
                    async move { Json(json!({"ok":true,"url":url})) }
                }))
                .route("/file/{size}", axum::routing::get(move |axum::extract::Path(size): axum::extract::Path<usize>, headers: HeaderMap| {
                    observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    async move {
                        assert_eq!(headers["authorization"], "Bearer bot-fixture");
                        axum::body::Body::from_stream(futures_util::stream::iter([Ok::<_, std::io::Error>(vec![b'x'; size])]))
                    }
                }))).await.unwrap()
        });
        let file_origin = origin.clone();
        let peer = tokio::spawn(async move {
            let mut wire = accept_async(ws.accept().await.unwrap().0).await.unwrap();
            let message = |id: &str, last_size| {
                let file = |name, size| json!({"name":name,"mimetype":"text/plain","size":0,
                    "url_private_download":format!("{file_origin}/file/{size}")});
                json!({"type":"events_api","envelope_id":id,"payload":{
                    "type":"event_callback","team_id":"TTEAM",
                    "event":{"type":"message","user":"UOWNER","channel":"DDM","ts":"42.000001",
                        "subtype":"file_share","files":[file("first", 131072), file("second", last_size)]}
                }})
            };
            wire.send(Message::Text(json!({"type":"hello"}).to_string().into())).await.unwrap();
            for (id, last_size) in [("exact", 131072), ("oversize", 131073)] {
                wire.send(Message::Text(message(id, last_size).to_string().into())).await.unwrap();
                let ack = wire.next().await.unwrap().unwrap();
                assert_eq!(serde_json::from_str::<Value>(ack.to_text().unwrap()).unwrap(), json!({"envelope_id":id}));
            }
        });
        let api = SlackWebApi::new(&origin, "bot-fixture").unwrap();
        let foreign = SlackWebApi::new(&origin, "foreign-test-token").unwrap();
        let identity = api.identify(false).await.unwrap();
        let mut socket = api.connect_host_socket("app-fixture", &identity).await.unwrap();
        assert!(matches!(socket.next().await.unwrap(), SlackHostFrame::Hello));
        for exact in [true, false] {
            let SlackHostFrame::Delivery(delivery) = socket.next().await.unwrap() else { panic!("missing file delivery") };
            assert!(delivery.has_files());
            let files = socket.acknowledge(delivery, None).await.unwrap().files.unwrap();
            if exact {
                assert!(foreign.download_text_files(&files).await.is_err());
                assert_eq!(downloads.load(std::sync::atomic::Ordering::Relaxed), 0);
                let files = api.download_text_files(&files).await.unwrap();
                assert_eq!(files.iter().map(|(name, text)| (name.as_str(), text.len())).collect::<Vec<_>>(), [("first", 131072), ("second", 131072)]);
            } else {
                let error = api.download_text_files(&files).await.unwrap_err();
                assert_eq!(error.to_string(), "Slack attachment byte limit exceeded");
            }
        }
        assert_eq!(downloads.load(std::sync::atomic::Ordering::Relaxed), 4);
        peer.await.unwrap();
        server.abort();
    }).await.unwrap();
}

#[tokio::test]
async fn slack_bot_probe_is_bounded_and_app_errors_stay_sanitized() {
    use axum::{body::Body, response::Response};
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", http.local_addr().unwrap());
    let redirects = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let unexpected = redirects.clone();
    let app = Router::new()
        .route(
            "/api/auth.test",
            post(|headers: HeaderMap| async move {
                match headers["authorization"].to_str().unwrap() {
                    "Bearer probe" => Response::new(Body::from(r#"{"ok":true,"user_id":"UBOT"}"#)),
                    "Bearer large" => Response::new(Body::from(format!(
                        r#"{{"ok":true,"user_id":"UBOT","padding":"{}"}}"#,
                        "x".repeat(32768)
                    ))),
                    "Bearer redirect" => Response::builder()
                        .status(307)
                        .header("location", "/unexpected")
                        .body(Body::empty())
                        .unwrap(),
                    "Bearer bot-fixture" => Response::new(Body::from(
                        r#"{"ok":true,"user_id":"UBOT","team_id":"TTEAM"}"#,
                    )),
                    _ => panic!("unexpected authorization"),
                }
            }),
        )
        .route(
            "/api/apps.connections.open",
            post(|headers: HeaderMap| async move {
                Json(match headers["authorization"].to_str().unwrap() {
                    "Bearer reject-app" => json!({"ok":false,"error":"invalid_auth"}),
                    "Bearer unknown-app" => {
                        json!({"ok":false,"error":"test-sensitive-provider-value"})
                    }
                    _ => panic!("unexpected authorization"),
                })
            }),
        )
        .route(
            "/unexpected",
            post(move || {
                unexpected.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                async { Json(json!({"ok":true,"user_id":"UREDIRECT"})) }
            }),
        );
    let server = tokio::spawn(async move {
        axum::serve(http, app).await.unwrap();
    });
    use soulsteads_chat_connector::bot_http::{BotHttp, IdentityProbe, Platform};
    let probe = |token| BotHttp::new(Platform::Slack, &origin, token);
    assert!(matches!(
        probe("probe").probe_identity(Duration::from_secs(2)).await,
        Some(IdentityProbe::BotAuthenticatedAppPending)
    ));
    for denial in ["large", "redirect"] {
        assert!(
            probe(denial)
                .probe_identity(Duration::from_secs(2))
                .await
                .is_none()
        );
    }
    assert_eq!(redirects.load(std::sync::atomic::Ordering::Relaxed), 0);
    let api = SlackWebApi::new(&origin, "bot-fixture").unwrap();
    let identity = api.identify(false).await.unwrap();
    for (token, terminal, expected) in [
        ("reject-app", true, "invalid_auth"),
        ("unknown-app", false, "unrecognized response"),
    ] {
        let Err(error) = api.connect_host_socket(token, &identity).await else {
            panic!("invalid app token opened a connection")
        };
        assert_eq!(error.is_terminal_credential_error(), terminal);
        let diagnostic = error.to_string();
        assert!(diagnostic.contains(expected));
        assert!(
            !diagnostic.contains(token) && !diagnostic.contains("test-sensitive-provider-value")
        );
    }
    server.abort();
}

#[test]
fn private_blocks_use_the_same_scoped_route_as_callback_decoding() {
    let nonce = "00112233445566778899aabbccddeeff";
    assert_eq!(
        slack_host_menu_block_id("menu:", "CROOM", "42.000001", nonce).unwrap(),
        format!("menu:42.000001:{nonce}")
    );
    assert_eq!(
        slack_host_menu_block_id("menu:", "DROOM", "", nonce).unwrap(),
        format!("menu::{nonce}")
    );
    for (channel, thread, nonce) in [
        ("CROOM", "", nonce),
        ("GROOM", "", nonce),
        ("CROOM", "wrong-thread", nonce),
        ("CROOM", "42.000001", "short"),
    ] {
        assert!(slack_host_menu_block_id("menu:", channel, thread, nonce).is_none());
    }
}
