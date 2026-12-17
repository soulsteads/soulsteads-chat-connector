use super::*;
use crate::test_support::server;
const TIME: u64 = 1_531_420_618;

fn signature(body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(b"test-signing-key").unwrap();
    mac.update(b"v0:1531420618:");
    mac.update(body);
    let tag = mac.finalize().into_bytes();
    let mut signature = "v0=".to_string();
    for b in tag {
        use std::fmt::Write;
        write!(signature, "{b:02x}").unwrap();
    }
    signature
}

fn fixture() -> Value {
    json!({"type":"event_callback","team_id":"T10","api_app_id":"A20","event_id":"Ev30",
        "event":{"type":"message","text":"ping","channel":"C40","user":"U50","ts":"168000.0002","thread_ts":"168000.0001"}})
}

fn event(bot: &Slack, payload: Value) -> Result<Ingress, Error> {
    let bytes = serde_json::to_vec(&payload).unwrap();
    bot.event_at("1531420618", &signature(&bytes), &bytes, TIME)
}

#[test]
fn normal_signed_thread_message_can_be_a_host_command() {
    use crate::{access::ContextScope, commands::connector_fixture::*};
    let bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
    let mut payload = fixture();
    payload["event"]["text"] = json!(TEXT);
    let Ingress::Message(message) = event(&bot, payload).unwrap() else {
        panic!("ordinary signed Slack message not received");
    };
    assert_command(
        &message,
        Provider::Slack,
        "C40",
        ContextScope::Thread("168000.0001"),
        "U50",
    );
}

#[tokio::test]
async fn hosted_image_and_regular_file_roundtrip_in_original_thread() {
    use axum::{
        Router,
        body::Bytes,
        http::{HeaderMap, Uri},
        response::IntoResponse,
    };
    let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    bot.origin = format!("http://{}", listener.local_addr().unwrap());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let router = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
        let tx = tx.clone();
        async move {
            let path = uri.path();
            let response = match path {
                "/files-pri/a/image.png" => (200, b"\x89PNG\r\n\x1a\nimage".to_vec()),
                "/files-pri/a/notes.txt" => (200, b"hello world".to_vec()),
                "/api/files.getUploadURLExternal" => (
                    200,
                    serde_json::to_vec(&json!({
                        "ok": true, "upload_url": "https://files.slack.com/upload/v1/abcd",
                        "file_id": "F40"
                    }))
                    .unwrap(),
                ),
                "/upload/v1/abcd" => (200, b"OK".to_vec()),
                "/api/files.completeUploadExternal" => (
                    200,
                    serde_json::to_vec(&json!({
                        "ok":true,"files":[{"id":"F40"}]
                    }))
                    .unwrap(),
                ),
                _ => (404, Vec::new()),
            };
            tx.send((path.to_owned(), headers, body)).unwrap();
            (
                axum::http::StatusCode::from_u16(response.0).unwrap(),
                response.1,
            )
                .into_response()
        }
    });
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    for (index, (name, expected)) in [
        ("image.png", b"\x89PNG\r\n\x1a\nimage".as_slice()),
        ("notes.txt", b"hello world".as_slice()),
    ]
    .into_iter()
    .enumerate()
    {
        let mut input = fixture();
        if index == 1 {
            input["event"].as_object_mut().unwrap().remove("thread_ts");
        }
        input["event"]["subtype"] = "file_share".into();
        input["event"]["text"] = "".into();
        input["event"]["files"] = json!([{
            "name": name,
            "size": expected.len(),
            "mode": "hosted",
            "url_private_download": format!("https://files.slack.com/files-pri/a/{name}"),
        }]);
        let Ingress::Message(incoming) = event(&bot, input).unwrap() else {
            panic!("file-only Slack event was not admitted");
        };
        assert_eq!(incoming.text(), "");
        assert_eq!(incoming.attachment().unwrap().filename, name);
        let wrong = Slack::new("xoxb-other", "test-signing-key", "T11", "A20").unwrap();
        assert!(matches!(
            wrong.receive_attachment(&incoming).await,
            Err(Error::WrongDestination)
        ));
        let attachment = bot.receive_attachment(&incoming).await.unwrap().unwrap();
        assert_eq!(attachment.filename(), name);
        assert_eq!(attachment.bytes(), expected);
        let caption = if index == 0 { "Image <@U50>" } else { "" };
        assert_eq!(
            bot.reply_with_attachment_in_context(&incoming, caption, &attachment)
                .await
                .unwrap()
                .message_id,
            "F40"
        );
        let (path, headers, _) = rx.recv().await.unwrap();
        assert_eq!(path, format!("/files-pri/a/{name}"));
        assert_eq!(headers["authorization"], "Bearer xoxb-test");
        let (path, headers, body) = rx.recv().await.unwrap();
        assert_eq!(path, "/api/files.getUploadURLExternal");
        assert_eq!(headers["authorization"], "Bearer xoxb-test");
        assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
        let fields: std::collections::BTreeMap<_, _> =
            url::form_urlencoded::parse(&body).into_owned().collect();
        assert_eq!(fields["filename"], name);
        assert_eq!(fields["length"], expected.len().to_string());
        let (path, headers, payload) = rx.recv().await.unwrap();
        assert_eq!(path, "/upload/v1/abcd");
        assert!(!headers.contains_key("authorization"));
        assert_eq!(payload.as_ref(), expected);
        let (path, headers, body) = rx.recv().await.unwrap();
        assert_eq!(path, "/api/files.completeUploadExternal");
        assert_eq!(headers["authorization"], "Bearer xoxb-test");
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["channel_id"], "C40");
        if index == 0 {
            assert_eq!(body["thread_ts"], "168000.0001");
        } else {
            assert!(body.get("thread_ts").is_none());
        }
        assert_eq!(body["files"][0]["id"], "F40");
        if index == 0 {
            let blocks: Value = serde_json::from_str(body["blocks"].as_str().unwrap()).unwrap();
            assert_eq!(blocks[0]["text"]["type"], "plain_text");
            assert_eq!(blocks[0]["text"]["text"], caption);
        } else {
            assert!(body.get("blocks").is_none());
        }
    }
    server.abort();
}

#[tokio::test]
async fn explicit_context_posts_in_the_main_channel_without_creating_a_thread() {
    let (url, calls) = server(vec![(
        200,
        "",
        json!({"ok": true, "ts":"168000.0003"}).to_string(),
    )]);
    let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
    bot.origin = url;
    let mut payload = fixture();
    payload["event"]
        .as_object_mut()
        .unwrap()
        .remove("thread_ts");
    let Ingress::Message(event) = event(&bot, payload).unwrap() else {
        panic!("missing main-channel event")
    };
    assert_eq!(event.context(), crate::ChatContext::Main);
    crate::Chat::respond_in_context(&bot, &event, "**Hello**")
        .await
        .unwrap();
    let call = calls.recv().unwrap();
    assert!(call.request.starts_with("POST /api/chat.postMessage "));
    assert_eq!(call.body["channel"], "C40");
    assert!(call.body.get("thread_ts").is_none());
}

#[tokio::test]
async fn signed_message_replies_to_root_and_checks_installation() {
    let (url, calls) = server(vec![(
        200,
        "",
        json!({"ok":true,"ts":"168000.0003"}).to_string(),
    )]);
    let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
    bot.origin = url;
    let Ingress::Message(incoming) = event(&bot, fixture()).unwrap() else {
        panic!("missing text event");
    };
    assert_eq!(incoming.event_id(), "Ev30");
    assert_eq!(incoming.conversation_id(), "C40");
    assert_eq!(incoming.thread_id(), Some("168000.0001"));
    assert_eq!(
        incoming.context(),
        crate::ChatContext::Thread("168000.0001")
    );
    let different = Slack::new("xoxb-other", "test-signing-key", "T11", "A20").unwrap();
    assert_eq!(
        different.reply(&incoming, "blocked").await,
        Err(Error::WrongDestination)
    );
    let wrong = event(&different, fixture()).unwrap_err();
    assert_eq!(wrong, Error::WrongDestination);
    assert_eq!(
        bot.reply(&incoming, "plain *text* <@U99> &")
            .await
            .unwrap()
            .message_id,
        "168000.0003"
    );
    let call = calls.recv().unwrap();
    assert!(call.request.starts_with("POST /api/chat.postMessage "));
    assert!(
        call.headers
            .iter()
            .any(|line| line.eq_ignore_ascii_case("authorization: Bearer xoxb-test"))
    );
    assert_eq!(call.body["thread_ts"], "168000.0001");
    assert_eq!(call.body["channel"], "C40");
    assert_eq!(call.body["mrkdwn"], false);
    assert_eq!(call.body["text"], "plain *text* &lt;@U99&gt; &amp;");
}

#[tokio::test]
async fn generic_response_and_tool_preview_use_slack_markup_in_the_original_thread() {
    use crate::{
        Chat,
        format::{ToolPreview, ToolStatus},
    };
    let response = (200, "", json!({"ok":true,"ts":"168000.0003"}).to_string());
    let (origin, calls) = server(vec![response.clone(), response]);
    let mut slack = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
    slack.origin = origin;
    let Ingress::Message(incoming) = event(&slack, fixture()).unwrap() else {
        panic!("missing signed message");
    };
    slack
        .respond(&incoming, "**Ready** `BUILD_OK` <@U99>")
        .await
        .unwrap();
    slack
        .show_tool(
            &incoming,
            "exec_command",
            ToolStatus::Completed,
            ToolPreview {
                command: Some("cargo test --locked"),
                ..ToolPreview::default()
            },
        )
        .await
        .unwrap();
    let reply = calls.recv().unwrap();
    let tool = calls.recv().unwrap();
    for call in [&reply, &tool] {
        assert_eq!(call.body["channel"], "C40");
        assert_eq!(call.body["thread_ts"], "168000.0001");
        assert_eq!(call.body["mrkdwn"], true);
        assert_eq!(call.body["link_names"], false);
    }
    let text = reply.body["text"].as_str().unwrap();
    assert!(text.starts_with("*Ready* `BUILD_OK` "));
    assert!(text.contains("&lt;") && !text.contains("<@U99>"));
    let text = tool.body["text"].as_str().unwrap();
    assert!(text.contains("💻 Terminal") && text.contains("cargo test --locked"));
    assert!(!text.contains("Output"));
}

#[test]
fn signature_gate_challenge_root_message_and_bot_filter() {
    let bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
    let bytes = br#"{"type":"url_verification","challenge":"test-proof"}"#;
    let signed = signature(bytes);
    assert_eq!(
        signed,
        "v0=c889883230db6a6b0db112ba692d62e4ebf0e438417f1f48367f1f7f1c029803"
    );
    assert!(
        matches!(bot.event_at("1531420618", &signed, bytes, TIME).unwrap(), Ingress::Challenge(challenge) if challenge == "test-proof")
    );
    assert_eq!(
        bot.event_at("1531420618", &signed, bytes, TIME + 301)
            .unwrap_err(),
        Error::Authentication
    );
    assert_eq!(
        bot.event_at("1531420618", &signed, bytes, TIME - 301)
            .unwrap_err(),
        Error::Authentication
    );
    assert_eq!(
        bot.event_at("1531420618", &signed, b"{}", TIME)
            .unwrap_err(),
        Error::Authentication
    );
    let mut root = fixture();
    root["event"].as_object_mut().unwrap().remove("thread_ts");
    let Ingress::Message(incoming) = event(&bot, root.clone()).unwrap() else {
        panic!("missing root");
    };
    assert_eq!(incoming.thread_id(), Some("168000.0002"));
    assert_eq!(incoming.context(), crate::ChatContext::Main);
    root["event"]["bot_id"] = json!("B90");
    assert!(matches!(event(&bot, root).unwrap(), Ingress::Ignored));
}

#[tokio::test]
async fn events_api_typing_does_not_post_to_slack() {
    use crate::{Typing, TypingOutcome};
    let (url, calls) = server(vec![]);
    let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
    bot.origin = url.clone();
    let mut other = Slack::new("xoxb-test", "test-signing-key", "T11", "A20").unwrap();
    other.origin = url;
    let Ingress::Message(incoming) = event(&bot, fixture()).unwrap() else {
        panic!("missing text event");
    };
    assert_eq!(other.typing(&incoming).await, Err(Error::WrongDestination));
    assert_eq!(bot.typing(&incoming).await, Ok(TypingOutcome::Unsupported));
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn edits_only_the_posted_slack_reply_without_reposting() {
    let (origin, calls) = server(vec![
        (
            200,
            "",
            json!({"ok":true,"channel":"C40","ts":"168000.0003"}).to_string(),
        ),
        (
            200,
            "",
            json!({"ok":false,"error":"message_not_found"}).to_string(),
        ),
    ]);
    let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
    bot.origin = origin.clone();
    let mut other_bot = Slack::new("xoxb-test", "test-signing-key", "T11", "A20").unwrap();
    other_bot.origin = origin;
    let Ingress::Message(to) = event(&bot, fixture()).unwrap() else {
        panic!("expected message");
    };
    let mut different = fixture();
    different["event"]["thread_ts"] = json!("168000.0123");
    let Ingress::Message(wrong_thread) = event(&bot, different).unwrap() else {
        panic!("expected message");
    };
    let posted = crate::PostedReply::new(
        &to,
        Receipt {
            message_id: "168000.0003".into(),
        },
    );
    let text = crate::format::render(Provider::Slack, "**Complete** <@U99>");
    assert!(bot.supports_edits());
    assert_eq!(
        bot.edit_formatted(&wrong_thread, &posted, &text).await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        other_bot.edit_formatted(&to, &posted, &text).await,
        Err(Error::WrongDestination)
    );
    let formatted_for_telegram = crate::format::render(Provider::Telegram, "wrong");
    assert_eq!(
        bot.edit_formatted(&to, &posted, &formatted_for_telegram)
            .await,
        Err(Error::WrongDestination)
    );
    bot.edit_formatted(&to, &posted, &text).await.unwrap();
    assert_eq!(
        bot.edit_formatted(&to, &posted, &text).await,
        Err(Error::ProviderRejected)
    );
    for call in calls.iter() {
        assert!(call.request.starts_with("POST /api/chat.update "));
        assert!(
            call.headers
                .iter()
                .any(|line| line.eq_ignore_ascii_case("authorization: Bearer xoxb-test"))
        );
        assert_eq!(
            call.body,
            json!({
                "channel":"C40","ts":"168000.0003","text":"*Complete* &lt;@U99&gt;",
                "parse":"none","link_names":false,"reply_broadcast":false
            })
        );
    }
}

#[tokio::test]
async fn automatic_turn_keeps_slack_main_and_thread_posts_in_the_source_context() {
    use crate::{AgentEvent, ToolDisplay, ToolUpdate, Turn, format::ToolStatus};

    for expected_thread in [None, Some("168000.0001")] {
        let (origin, calls) = server(vec![
            (
                200,
                "",
                json!({"ok":true,"channel":"C40","ts":"168000.0003"}).to_string(),
            ),
            (
                200,
                "",
                json!({"ok":true,"channel":"C40","ts":"168000.0003"}).to_string(),
            ),
            (
                200,
                "",
                json!({"ok":true,"channel":"C40","ts":"168000.0004"}).to_string(),
            ),
        ]);
        let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = origin;
        let mut payload = fixture();
        if expected_thread.is_none() {
            payload["event"]
                .as_object_mut()
                .unwrap()
                .remove("thread_ts");
        }
        let Ingress::Message(incoming) = event(&bot, payload).unwrap() else {
            panic!("missing signed message");
        };
        let mut turn = Turn::new(&bot, &incoming, ToolDisplay::default());
        for status in [ToolStatus::Running, ToolStatus::Completed] {
            turn.handle(AgentEvent::Tool(ToolUpdate::new(
                "1",
                "exec_command",
                status,
            )))
            .await
            .unwrap();
        }
        turn.handle(AgentEvent::Final("**Ready**")).await.unwrap();
        let activity = calls.recv().unwrap();
        let update = calls.recv().unwrap();
        let reply = calls.recv().unwrap();
        for post in [activity, reply] {
            assert!(post.request.starts_with("POST /api/chat.postMessage "));
            assert_eq!(post.body["thread_ts"].as_str(), expected_thread);
        }
        assert!(update.request.starts_with("POST /api/chat.update "));
        assert_eq!(update.body["ts"], "168000.0003");
        assert!(update.body.get("thread_ts").is_none());
        assert!(calls.try_recv().is_err());
    }
}
