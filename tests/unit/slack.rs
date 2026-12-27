use super::*;
use crate::{
    access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
    test_support::server,
};
#[path = "slack/deferred.rs"]
mod deferred;

const TIME: u64 = 1_531_420_618;

fn signature(body: &[u8]) -> String {
    signature_at("1531420618", body)
}

fn signature_at(timestamp: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(b"test-signing-key").unwrap();
    mac.update(b"v0:");
    mac.update(timestamp.as_bytes());
    mac.update(b":");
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

fn menu_rule(context: ContextScope<'static>) -> AccessRule<'static> {
    AccessRule {
        provider: Provider::Slack,
        conversation: "C40",
        context,
        sender: SenderScope::Exact("U50"),
        interaction: Interaction::Command,
    }
}

#[tokio::test]
async fn slack_main_menu_does_not_start_or_accept_a_thread() {
    let (origin, calls) = server(vec![(
        200,
        "",
        json!({"ok":true,"ts":"168001.0002","channel":"C40"}).to_string(),
    )]);
    let mut bot = Slack::new("xoxb-fixture", "test-signing-key", "T10", "A20").unwrap();
    bot.origin = origin;
    let mut incoming = fixture();
    incoming["event"]
        .as_object_mut()
        .unwrap()
        .remove("thread_ts");
    let Ingress::Message(inbound) = event(&bot, incoming).unwrap() else {
        panic!();
    };
    let rules = [menu_rule(ContextScope::Main)];
    let policy = AccessPolicy::new(&rules);
    let menu = bot
        .post_menu(
            &inbound,
            "Choose",
            "main_menu",
            MenuStyle::Buttons,
            &[MenuChoice {
                id: "yes",
                label: "Yes",
            }],
            &policy,
        )
        .await
        .unwrap();
    assert_eq!(inbound.context(), crate::ChatContext::Main);
    assert_eq!(menu.thread_id(), None);
    let call = calls.recv().unwrap();
    assert_eq!(call.body["channel"], "C40");
    assert!(call.body.get("thread_ts").is_none());
    let mut payload = json!({
        "type":"block_actions","api_app_id":"A20","team":{"id":"T10"},"user":{"id":"U50"},
        "channel":{"id":"C40"},"container":{"type":"message","channel_id":"C40","message_ts":"168001.0002"},
        "message":{"ts":"168001.0002"},
        "actions":[{"type":"button","value":"yes","action_id":"main_menu:yes","block_id":"main_menu"}]
    });
    let resolve = |data: &Value| {
        let mut form = reqwest::Url::parse("https://slack.com/").unwrap();
        form.query_pairs_mut()
            .append_pair("payload", &data.to_string());
        let bytes = form.query().unwrap().as_bytes();
        bot.menu_action_at(&menu, "1531420618", &signature(bytes), bytes, TIME, &policy)
    };
    assert_eq!(resolve(&payload), Ok("yes"));
    payload["container"]["thread_ts"] = json!("168000.0001");
    assert_eq!(resolve(&payload), Err(Error::WrongDestination));
}

#[tokio::test]
async fn scoped_slack_dropdown_and_button_roundtrip() {
    let (origin, calls) = server(vec![
        (
            200,
            "",
            json!({"ok":true,"ts":"168001.0003","channel":"C40"}).to_string(),
        ),
        (
            200,
            "",
            json!({"ok":true,"ts":"168001.0004","channel":"C40"}).to_string(),
        ),
    ]);
    let mut bot = Slack::new("xoxb-fixture", "test-signing-key", "T10", "A20").unwrap();
    bot.origin = origin;
    let Ingress::Message(inbound) = event(&bot, fixture()).unwrap() else {
        panic!();
    };
    let choices = [
        MenuChoice {
            id: "fast",
            label: "Fast answer",
        },
        MenuChoice {
            id: "slow",
            label: "Thorough",
        },
    ];
    let form = |value: &Value| {
        let mut encoded = reqwest::Url::parse("https://slack.com/").unwrap();
        encoded
            .query_pairs_mut()
            .append_pair("payload", &value.to_string());
        encoded.query().unwrap().as_bytes().to_vec()
    };
    let rule = menu_rule(ContextScope::Thread("168000.0001"));
    let rules = [rule];
    let policy = AccessPolicy::new(&rules);
    let text_rules = [AccessRule {
        interaction: Interaction::Text,
        ..rule
    }];
    let text_only = AccessPolicy::new(&text_rules);
    let revoked = AccessPolicy::new(&[]);
    for denied in [&revoked, &text_only] {
        assert!(matches!(
            bot.post_menu(
                &inbound,
                "Do not post",
                "denied",
                MenuStyle::Buttons,
                &choices,
                denied
            )
            .await,
            Err(Error::WrongDestination)
        ));
    }
    assert!(calls.try_recv().is_err());
    for (style, post, id) in [
        (MenuStyle::Dropdown, "168001.0003", "m1"),
        (MenuStyle::Buttons, "168001.0004", "m2"),
    ] {
        let menu = bot
            .post_menu(&inbound, "Pick detail", id, style, &choices, &policy)
            .await
            .unwrap();
        assert_eq!(menu.message_id(), post);
        assert_eq!(menu.thread_id(), Some("168000.0001"));
        let call = calls.recv().unwrap();
        assert!(call.request.starts_with("POST /api/chat.postMessage "));
        assert_eq!(call.body["channel"], "C40");
        assert_eq!(call.body["thread_ts"], "168000.0001");
        assert_eq!(call.body["blocks"][1]["block_id"], id);
        let action = match style {
            MenuStyle::Dropdown => {
                assert_eq!(
                    call.body["blocks"][1]["elements"][0]["options"][1]["value"],
                    "slow"
                );
                json!({"type":"static_select","action_id":id,"block_id":id,"selected_option":{"value":"slow"}})
            }
            MenuStyle::Buttons => {
                assert_eq!(
                    call.body["blocks"][1]["elements"][1]["action_id"],
                    "m2:slow"
                );
                json!({"type":"button","action_id":"m2:slow","block_id":id,"value":"slow"})
            }
        };
        let payload = json!({
            "type":"block_actions","api_app_id":"A20","team":{"id":"T10"},"user":{"id":"U50"},
            "channel":{"id":"C40"},"container":{"type":"message","channel_id":"C40","message_ts":post},
            "message":{"ts":post,"thread_ts":"168000.0001"},"actions":[action]
        });
        let body = form(&payload);
        assert_eq!(
            bot.menu_action_at(&menu, "1531420618", &signature(&body), &body, TIME, &policy),
            Ok("slow")
        );
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .to_string();
        let signed = signature_at(&timestamp, &body);
        assert_eq!(
            bot.menu_action(&menu, &timestamp, &signed, &body, &policy),
            Ok("slow")
        );
        for denied in [&revoked, &text_only] {
            assert_eq!(
                bot.menu_action(&menu, &timestamp, &signed, &body, denied),
                Err(Error::WrongDestination)
            );
        }
        assert_eq!(
            bot.menu_action_at(
                &menu,
                "1531420618",
                &signature(b"not that payload"),
                &body,
                TIME,
                &policy,
            ),
            Err(Error::Authentication)
        );
        assert_eq!(
            bot.menu_action_at(
                &menu,
                "1531420618",
                &signature(&body),
                &body,
                TIME + 301,
                &policy
            ),
            Err(Error::Authentication)
        );
        for (path, value) in [
            ("/user/id", "U51"),
            ("/channel/id", "C42"),
            ("/api_app_id", "A21"),
            ("/team/id", "T11"),
            ("/container/message_ts", "168001.0006"),
            ("/message/thread_ts", "168000.0002"),
            ("/actions/0/block_id", "other"),
        ] {
            let mut altered = payload.clone();
            *altered.pointer_mut(path).unwrap() = json!(value);
            let body = form(&altered);
            assert_eq!(
                bot.menu_action_at(&menu, "1531420618", &signature(&body), &body, TIME, &policy),
                Err(Error::WrongDestination)
            );
        }
        let mut altered = payload;
        match style {
            MenuStyle::Dropdown => {
                altered["actions"][0]["selected_option"]["value"] = json!("missing")
            }
            MenuStyle::Buttons => {
                altered["actions"][0]["action_id"] = json!("m2:missing");
                altered["actions"][0]["value"] = json!("missing");
            }
        };
        let body = form(&altered);
        assert_eq!(
            bot.menu_action_at(&menu, "1531420618", &signature(&body), &body, TIME, &policy),
            Err(Error::Payload)
        );
    }
    assert!(calls.try_recv().is_err());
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
async fn attachment_upload_rejects_bad_tickets_and_stops_on_failed_steps() {
    use axum::{
        Router,
        body::Bytes,
        http::{HeaderMap, StatusCode, Uri},
        response::IntoResponse,
    };

    let valid_ticket = json!({
        "ok": true, "upload_url": "https://files.slack.com/upload/v1/fixture",
        "file_id": "F40"
    });
    let valid_completion = json!({"ok": true, "files": [{"id": "F40"}]});
    let mut cases = Vec::new();
    for url in [
        "http://files.slack.com/upload/v1/fixture",
        "https://example.invalid/upload/v1/fixture",
        "https://files.slack.com/files-pri/fixture",
    ] {
        let mut ticket = valid_ticket.clone();
        ticket["upload_url"] = json!(url);
        cases.push((ticket, 200, valid_completion.clone(), Error::Payload, 1));
    }
    for key in ["file_id", "upload_url", "ok"] {
        let mut ticket = valid_ticket.clone();
        ticket.as_object_mut().unwrap().remove(key);
        cases.push((ticket, 200, valid_completion.clone(), Error::Payload, 1));
    }
    cases.push((
        valid_ticket.clone(),
        302,
        valid_completion.clone(),
        Error::Rejected(302),
        2,
    ));
    cases.push((
        valid_ticket.clone(),
        500,
        valid_completion.clone(),
        Error::Rejected(500),
        2,
    ));
    for completion in [
        json!({"ok":true,"files":[]}),
        json!({"ok":true,"files":[{"id":"F41"}]}),
        json!({"ok":false,"error":"fixture-private-response"}),
    ] {
        let expected = if completion["ok"] == true {
            Error::Payload
        } else {
            Error::ProviderRejected
        };
        cases.push((valid_ticket.clone(), 200, completion, expected, 3));
    }

    for (ticket, upload_status, completion, expected, count) in cases {
        let mut bot = Slack::new("xoxb-fixture", "test-signing-key", "T10", "A20").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        bot.origin = format!("http://{}", listener.local_addr().unwrap());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let router = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
            let tx = tx.clone();
            let ticket = ticket.clone();
            let completion = completion.clone();
            async move {
                let path = uri.path().to_owned();
                tx.send((path.clone(), headers, body)).unwrap();
                match path.as_str() {
                    "/api/files.getUploadURLExternal" => {
                        (StatusCode::OK, ticket.to_string()).into_response()
                    }
                    "/upload/v1/fixture" => (
                        StatusCode::from_u16(upload_status).unwrap(),
                        [("location", "/unexpected"), ("content-type", "text/plain")],
                        "fixture-private-response",
                    )
                        .into_response(),
                    "/api/files.completeUploadExternal" => {
                        (StatusCode::OK, completion.to_string()).into_response()
                    }
                    _ => (StatusCode::BAD_REQUEST, "unexpected request").into_response(),
                }
            }
        });
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let Ingress::Message(message) = event(&bot, fixture()).unwrap() else {
            panic!("fixture message was not admitted");
        };
        let file = Attachment::new("notes.txt", b"synthetic contents".to_vec()).unwrap();
        let err = bot
            .reply_with_attachment(&message, "", &file)
            .await
            .unwrap_err();
        assert_eq!(err, expected);
        let rendered = format!("{err:?} / {err}");
        for private in [
            "xoxb-fixture",
            "fixture-private-response",
            "synthetic contents",
            "/upload/v1/fixture",
        ] {
            assert!(!rendered.contains(private));
        }

        let paths = [
            "/api/files.getUploadURLExternal",
            "/upload/v1/fixture",
            "/api/files.completeUploadExternal",
        ];
        for (index, path) in paths[..count].iter().enumerate() {
            let (observed, headers, body) = rx.try_recv().expect("expected request");
            assert_eq!(observed, *path);
            if index == 1 {
                assert!(!headers.contains_key("authorization"));
                assert_eq!(headers["content-type"], "application/octet-stream");
                assert_eq!(body.as_ref(), file.bytes());
            } else {
                assert_eq!(headers["authorization"], "Bearer xoxb-fixture");
            }
        }
        assert!(
            rx.try_recv().is_err(),
            "no retry, redirect or extra completion"
        );
        server.abort();
    }
}

#[tokio::test]
async fn attachment_upload_validates_bound_installation_and_file_before_network() {
    use axum::{Router, http::StatusCode};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let router = Router::new().fallback(move || {
        let tx = tx.clone();
        async move {
            tx.send(()).unwrap();
            StatusCode::BAD_REQUEST
        }
    });
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut bot = Slack::new("xoxb-fixture", "test-signing-key", "T10", "A20").unwrap();
    bot.origin = origin.clone();
    let Ingress::Message(message) = event(&bot, fixture()).unwrap() else {
        panic!("fixture message was not admitted");
    };
    let file = Attachment::new("fixture.txt", vec![0; 1]).unwrap();
    for (team, app) in [("T11", "A20"), ("T10", "A21")] {
        let mut wrong = Slack::new("xoxb-other", "test-signing-key", team, app).unwrap();
        wrong.origin = origin.clone();
        assert_eq!(
            wrong.reply_with_attachment(&message, "", &file).await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            wrong
                .reply_with_attachment_in_context(&message, "", &file)
                .await,
            Err(Error::WrongDestination)
        );
    }
    assert_eq!(
        bot.reply_with_attachment(&message, &"x".repeat(3001), &file)
            .await,
        Err(Error::TextLimit)
    );
    assert!(Attachment::new("fixture.txt", vec![0; MAX_ATTACHMENT_BYTES]).is_ok());
    assert!(matches!(
        Attachment::new("fixture.txt", vec![0; MAX_ATTACHMENT_BYTES + 1]),
        Err(Error::AttachmentLimit)
    ));
    assert!(matches!(
        Attachment::new("not/a/basename.txt", vec![0]),
        Err(Error::AttachmentLimit)
    ));
    assert!(
        rx.try_recv().is_err(),
        "no upload initiated before admission"
    );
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
async fn issued_slack_approval_reactions_preserve_actor_post_and_chat_context() {
    use crate::access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope};
    let (origin, calls) = server(vec![
        (
            200,
            "",
            json!({"ok":true,"ts":"168001.0003","channel":"C40"}).to_string(),
        ),
        (200, "", json!({"ok":true}).to_string()),
        (200, "", json!({"ok":true}).to_string()),
        (
            200,
            "",
            json!({"ok":true,"ts":"168001.0004","channel":"C40"}).to_string(),
        ),
        (200, "", json!({"ok":true}).to_string()),
        (
            200,
            "",
            json!({"ok":false,"error":"not_allowed"}).to_string(),
        ),
    ]);
    let mut bot = Slack::new("xoxb-fixture", "test-signing-key", "T10", "A20").unwrap();
    bot.origin = origin;
    for (thread, post) in [(true, "168001.0003"), (false, "168001.0004")] {
        let mut incoming = fixture();
        if !thread {
            incoming["event"]
                .as_object_mut()
                .unwrap()
                .remove("thread_ts");
        }
        let Ingress::Message(inbound) = event(&bot, incoming).unwrap() else {
            panic!();
        };
        let rules = [AccessRule {
            provider: Provider::Slack,
            conversation: "C40",
            context: if thread {
                ContextScope::Thread("168000.0001")
            } else {
                ContextScope::Main
            },
            sender: SenderScope::Exact("U50"),
            interaction: Interaction::Approval,
        }];
        let policy = AccessPolicy::new(&rules);
        let deny = AccessPolicy::new(&[]);
        assert!(matches!(
            bot.post_approval_reactions(&inbound, "Allow?", &deny).await,
            Err(Error::Authentication)
        ));
        assert!(calls.try_recv().is_err());
        let prompt = bot
            .post_approval_reactions(&inbound, "Allow?", &policy)
            .await
            .unwrap();
        assert_eq!(prompt.message_timestamp(), post);
        assert_eq!(prompt.original_message().context(), inbound.context());
        let sent = calls.recv().unwrap();
        assert!(sent.request.starts_with("POST /api/chat.postMessage "));
        assert_eq!(
            sent.body.get("thread_ts").and_then(Value::as_str),
            thread.then_some("168000.0001")
        );
        for name in ["white_check_mark", "x"] {
            let seed = calls.recv().unwrap();
            assert!(seed.request.starts_with("POST /api/reactions.add "));
            assert_eq!(
                seed.body,
                json!({"channel":"C40","name":name,"timestamp":post})
            );
        }
        assert_eq!(prompt.failed_seeds().len(), usize::from(!thread));
        let decide = |p: &Value, policy| {
            let body = serde_json::to_vec(p).unwrap();
            bot.approval_reaction_at(
                &prompt,
                "1531420618",
                &signature(&body),
                &body,
                TIME,
                policy,
            )
        };
        let good = json!({"type":"event_callback","team_id":"T10","api_app_id":"A20","event_id":"Ev42",
            "event":{"type":"reaction_added","user":"U50","reaction":"white_check_mark","item":{"type":"message","channel":"C40","ts":post}}});
        let hit = decide(&good, &policy).unwrap().unwrap();
        assert_eq!(hit.event_id(), "Ev42");
        assert_eq!(
            hit.authorized_decision(&policy),
            Some(ApprovalDecision::Approve)
        );
        assert_eq!(hit.authorized_decision(&deny), None);
        assert!(decide(&good, &deny).unwrap().is_none());
        let mut refusal = good.clone();
        refusal["event"]["reaction"] = json!("x");
        assert_eq!(
            decide(&refusal, &policy)
                .unwrap()
                .unwrap()
                .authorized_decision(&policy),
            Some(ApprovalDecision::Deny)
        );
        for (path, v) in [
            ("/team_id", "T11"),
            ("/api_app_id", "A21"),
            ("/event/user", "U51"),
            ("/event/item/type", "file"),
            ("/event/item/channel", "C41"),
            ("/event/item/ts", "168001.0005"),
            ("/event/reaction", "wave"),
            ("/event/type", "reaction_removed"),
        ] {
            let mut p = good.clone();
            *p.pointer_mut(path).unwrap() = json!(v);
            assert!(decide(&p, &policy).unwrap().is_none());
        }
        let body = serde_json::to_vec(&good).unwrap();
        assert!(matches!(
            bot.approval_reaction_at(
                &prompt,
                "1531420618",
                &signature(b"tampered"),
                &body,
                TIME,
                &policy
            ),
            Err(Error::Authentication)
        ));
        assert!(matches!(
            bot.approval_reaction_at(
                &prompt,
                "1531420618",
                &signature(&body),
                &body,
                TIME + 301,
                &policy
            ),
            Err(Error::Authentication)
        ));
    }
    assert!(calls.try_recv().is_err());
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

#[tokio::test]
async fn quote_uses_the_exact_inbound_excerpt_without_changing_thread_root() {
    for threaded in [false, true] {
        let (url, calls) = server(vec![(
            200,
            "",
            json!({"ok": true, "ts":"168000.0003"}).to_string(),
        )]);
        let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = url;
        let mut payload = fixture();
        if !threaded {
            payload["event"]
                .as_object_mut()
                .unwrap()
                .remove("thread_ts");
        }
        payload["event"]["text"] = json!(format!(
            "Exact <!channel> *source*\n\n> {}",
            "é".repeat(180)
        ));
        let Ingress::Message(event) = event(&bot, payload).unwrap() else {
            panic!("missing inbound message")
        };
        let wrong_bot = Slack::new("xoxb-other", "test-signing-key", "T11", "A20").unwrap();
        assert_eq!(
            crate::Chat::respond_quoted(&wrong_bot, &event, "not here").await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            crate::Chat::respond_quoted(&bot, &event, "   ").await,
            Err(Error::TextLimit)
        );
        let mut turn =
            crate::Turn::new(&bot, &event, crate::ToolDisplay::default()).with_quoted_reply();
        turn.handle(crate::AgentEvent::Final("**Done**"))
            .await
            .unwrap();

        let sent = calls.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(sent.body["channel"], "C40");
        assert_eq!(
            sent.body["thread_ts"],
            if threaded {
                "168000.0001"
            } else {
                "168000.0002"
            }
        );
        assert_eq!(sent.body["link_names"], false);
        let body = sent.body["text"].as_str().unwrap();
        let (quote, reply) = body.split_once("\n\n").unwrap();
        assert!(quote.starts_with("> Exact &lt;!channel&gt; ＊source＊ &gt; é"));
        assert!(quote.ends_with('…'));
        assert_eq!(reply, "*Done*");
        assert!(calls.try_recv().is_err());
    }
}
