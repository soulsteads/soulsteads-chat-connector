use super::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::handshake::server::{Request, Response},
};

const BOT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const USER: &str = "uuuuuuuuuuuuuuuuuuuuuuuuuu";
const CHANNEL: &str = "cccccccccccccccccccccccccc";
const ROOT: &str = "rrrrrrrrrrrrrrrrrrrrrrrrrr";
const POST: &str = "pppppppppppppppppppppppppp";
const REPLY: &str = "eeeeeeeeeeeeeeeeeeeeeeeeee";
const TOKEN: &str = "test.bot.token";

fn post(root: &str) -> Value {
    json!({
        "id": POST,
        "user_id": USER,
        "channel_id": CHANNEL,
        "root_id": root,
        "type": "",
        "message": "ping",
        "delete_at": 0,
        "props": {}
    })
}

fn envelope(post: Value) -> Value {
    json!({
        "event": "posted",
        "seq": 1,
        "broadcast": {"channel_id": CHANNEL},
        "data": {"post": post.to_string()}
    })
}

#[test]
fn decoded_and_encoded_posts_keep_the_same_source_thread() {
    let origin = "https://mattermost.example.invalid/api/v4";
    let source = post(ROOT);
    let encoded = envelope(source.clone());
    let mut decoded = encoded.clone();
    decoded["data"]["post"] = source;
    for packet in [&encoded, &decoded] {
        let message = posted(packet, origin, BOT).expect("normal human post in either shape");
        assert_eq!(message.event_id(), POST);
        assert_eq!(message.conversation_id(), CHANNEL);
        assert_eq!(message.sender_id(), USER);
        assert_eq!(message.thread_id(), Some(ROOT));
        assert_eq!(message.text(), "ping");
    }
    let mut other_channel = decoded.clone();
    other_channel["broadcast"]["channel_id"] = json!("dddddddddddddddddddddddddd");
    assert!(posted(&other_channel, origin, BOT).is_none());
    let mut system = decoded.clone();
    system["data"]["post"]["type"] = json!("system_join_channel");
    assert!(posted(&system, origin, BOT).is_none());
    let mut self_post = decoded.clone();
    self_post["data"]["post"]["user_id"] = json!(BOT);
    assert!(posted(&self_post, origin, BOT).is_none());
    decoded["data"]["post"] = json!("not a Post object");
    assert!(posted(&decoded, origin, BOT).is_none());
}

struct Call {
    line: String,
    headers: Vec<String>,
    body: Vec<u8>,
}

async fn http_call(tcp: &mut TcpStream, status: &str, result: Value) -> Call {
    let mut line = String::new();
    let mut reader = BufReader::new(&mut *tcp);
    reader.read_line(&mut line).await.unwrap();
    let mut headers = Vec::new();
    let mut length = 0;
    loop {
        let mut header = String::new();
        assert_ne!(reader.read_line(&mut header).await.unwrap(), 0);
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some(size) = header.to_ascii_lowercase().strip_prefix("content-length: ") {
            length = size.parse().unwrap();
        }
        headers.push(header.to_owned());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.unwrap();
    let response = result.to_string();
    tcp.write_all(
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",
            response.len(),
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    tcp.shutdown().await.unwrap();
    Call {
        line,
        headers,
        body,
    }
}

fn auth(call: &Call) {
    assert!(
        call.headers
            .iter()
            .any(|header| header.eq_ignore_ascii_case(&format!("Authorization: Bearer {TOKEN}")))
    );
}

#[tokio::test]
async fn host_socket_keeps_challenge_and_typing_on_the_same_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = format!("http://{}/chat", listener.local_addr().unwrap());
    let fixture = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = accept_hdr_async(tcp, |request: &Request, response: Response| {
            assert_eq!(request.uri().path(), "/chat/api/v4/websocket");
            assert!(request.headers().get("authorization").is_none());
            Ok(response)
        })
        .await
        .unwrap();
        let auth: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(
            auth,
            json!({"seq":1,"action":"authentication_challenge","data":{"token":TOKEN}})
        );
        ws.send(json!({"seq_reply":1,"status":"OK"}).to_string().into())
            .await
            .unwrap();
        let typing: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(
            typing,
            json!({"seq":2,"action":"user_typing","data":{"channel_id":CHANNEL,"parent_id":ROOT}})
        );
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut wire = HostSocket::connect(&site, TOKEN).await.unwrap();
        assert!(matches!(
            wire.next_event().await.unwrap(),
            HostSocketEvent::Authenticated
        ));
        wire.typing(CHANNEL, ROOT).await.unwrap();
        fixture.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn upgraded_socket_and_rest_reply_keep_the_authenticated_thread() {
    use crate::{access::ContextScope, commands::connector_fixture::*};
    tokio::time::timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}/mattermost/", listener.local_addr().unwrap());
        let fixture = tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let me = http_call(&mut tcp, "200 OK", json!({"id":BOT,"is_bot":true})).await;
            assert!(me.line.starts_with("GET /mattermost/api/v4/users/me "));
            auth(&me);
            assert!(me.body.is_empty());

            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_hdr_async(tcp, |request: &Request, response: Response| {
                assert_eq!(request.uri().path(), "/mattermost/api/v4/websocket");
                assert_eq!(request.headers()["Authorization"], format!("Bearer {TOKEN}"));
                Ok(response)
            })
            .await
            .unwrap();
            let mut command = post(ROOT);
            command["message"] = json!(TEXT);
            for packet in [
                json!({"event":"hello","broadcast":{"user_id":BOT},"data":{"connection_id":"1"}}),
                envelope(json!({"id":POST,"user_id":BOT,"channel_id":CHANNEL,"root_id":ROOT,"type":"","message":"self"})),
                envelope(command),
            ] {
                ws.send(Frame::Text(packet.to_string().into())).await.unwrap();
            }
            // Verify that pings are handled even while the application does
            // not call next_message again and is about to issue its reply.
            ws.send(Frame::Ping(b"fixture".to_vec().into())).await.unwrap();
            assert_eq!(
                ws.next().await.unwrap().unwrap(),
                Frame::Pong(b"fixture".to_vec().into())
            );

            let (mut tcp, _) = listener.accept().await.unwrap();
            let send = http_call(&mut tcp, "201 Created", json!({"id":REPLY})).await;
            assert!(send.line.starts_with("POST /mattermost/api/v4/posts?silent=true "));
            auth(&send);
            assert_eq!(
                serde_json::from_slice::<Value>(&send.body).unwrap(),
                json!({"channel_id":CHANNEL,"root_id":ROOT,"message":format!("> {TEXT}\n\npong @\u{200b}channel")})
            );
            ws.close(None).await.unwrap();
        });

        let connector = Mattermost::new(&site, TOKEN, BOT).unwrap();
        let mut connection = connector.connect().await.unwrap();
        let incoming = connection.next_message().await.unwrap();
        assert_eq!(incoming.provider(), Provider::Mattermost);
        assert_eq!(incoming.event_id(), POST);
        assert_eq!(incoming.conversation_id(), CHANNEL);
        assert_eq!(incoming.thread_id(), Some(ROOT));
        assert_eq!(incoming.sender_id(), USER);
        assert_command(&incoming, Provider::Mattermost, CHANNEL, ContextScope::Thread(ROOT), USER);
        let wrong_site = Mattermost::new("https://other.example", TOKEN, BOT).unwrap();
        assert_eq!(
            wrong_site.reply(&incoming, "pong").await,
            Err(Error::WrongDestination)
        );
        let wrong_bot = Mattermost::new(&site, TOKEN, USER).unwrap();
        assert_eq!(
            wrong_bot.reply(&incoming, "pong").await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            connector.reply(&incoming, &"@".repeat(2001)).await,
            Err(Error::TextLimit)
        );
        assert_eq!(
            crate::Chat::respond_quoted(&connector, &incoming, "pong @channel").await.unwrap().message_id,
            REPLY
        );
        fixture.await.unwrap();
        assert!(matches!(
            connection.next_message().await,
            Err(Error::GatewayClosed(_))
        ));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mismatched_bot_identity_and_spurious_first_event_are_rejected() {
    tokio::time::timeout(Duration::from_secs(6), async {
        for wrong_rest in [true, false] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let site = format!("http://{}", listener.local_addr().unwrap());
            let fixture = tokio::spawn(async move {
                let (mut tcp, _) = listener.accept().await.unwrap();
                http_call(
                    &mut tcp,
                    "200 OK",
                    json!({"id":if wrong_rest { USER } else { BOT },"is_bot":true}),
                )
                .await;
                if !wrong_rest {
                    let (tcp, _) = listener.accept().await.unwrap();
                    let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                    ws.send(Frame::Text(envelope(post(ROOT)).to_string().into()))
                        .await
                        .unwrap();
                }
            });
            let connector = Mattermost::new(&site, TOKEN, BOT).unwrap();
            assert!(matches!(
                connector.connect().await,
                Err(Error::Authentication)
            ));
            fixture.await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn invalid_credential_urls_and_header_values_are_rejected() {
    for url in [
        "http://example.org/mattermost",
        "https://user@example.org",
        "https://example.org?key=bad",
        "https://example.org/#bad",
    ] {
        assert!(matches!(
            Mattermost::new(url, TOKEN, BOT),
            Err(Error::Configuration)
        ));
    }
    assert!(matches!(
        Mattermost::new("https://example.org", "line\r\nbreak", BOT),
        Err(Error::Configuration)
    ));
}

#[test]
fn processes_only_user_text_and_maps_top_level_to_its_own_thread() {
    let origin = "https://example.org/api/v4";
    let top = posted(&envelope(post("")), origin, BOT).unwrap();
    assert_eq!(top.thread_id(), None);
    assert_eq!(top.context(), crate::ChatContext::Main);
    let root = match top.destination.as_ref() {
        Destination::Mattermost { root, .. } => root,
        #[cfg(any(feature = "discord", feature = "slack", feature = "telegram"))]
        _ => unreachable!(),
    };
    assert_eq!(root, POST);
    for (path, value) in [
        ("/user_id", json!(BOT)),
        ("/root_id", json!("bad-root")),
        ("/message", json!(" ")),
        ("/type", json!("system_join_leave")),
        ("/delete_at", json!(42)),
        ("/props", json!({"from_bot":"true"})),
        ("/props", json!({"from_webhook":true})),
    ] {
        let mut original = post(ROOT);
        *original.pointer_mut(path).unwrap() = value;
        assert!(posted(&envelope(original), origin, BOT).is_none());
    }
    let mut mismatch = envelope(post(ROOT));
    mismatch["broadcast"]["channel_id"] = json!(ROOT);
    assert!(posted(&mismatch, origin, BOT).is_none());
}

#[tokio::test]
async fn missing_thread_does_not_retry_or_fall_back() {
    tokio::time::timeout(Duration::from_secs(6), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        let connector = Mattermost::new(&site, TOKEN, BOT).unwrap();
        let incoming = posted(&envelope(post(ROOT)), connector.api.as_str(), BOT).unwrap();
        let fixture = tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let send = http_call(&mut tcp, "400 Bad Request", json!({"id":"missing"})).await;
            assert_eq!(
                serde_json::from_slice::<Value>(&send.body).unwrap()["root_id"],
                ROOT
            );
            assert!(
                tokio::time::timeout(Duration::from_millis(100), listener.accept())
                    .await
                    .is_err()
            );
        });
        assert_eq!(
            connector.reply(&incoming, "pong").await,
            Err(Error::Rejected(400))
        );
        fixture.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn typing_uses_same_mattermost_subpath_channel_and_thread() {
    use crate::{Typing, TypingOutcome, test_support::server};
    let (url, calls) = server(vec![(200, "", "{}".into())]);
    let bot = Mattermost::new(&format!("{url}/mattermost"), TOKEN, BOT).unwrap();
    let other = Mattermost::new(&url, TOKEN, BOT).unwrap();
    let msg = posted(&envelope(post(ROOT)), bot.api.as_str(), BOT).unwrap();
    assert_eq!(other.typing(&msg).await, Err(Error::WrongDestination));
    assert_eq!(bot.typing(&msg).await, Ok(TypingOutcome::Sent));
    let call = calls.recv().unwrap();
    assert!(
        call.request
            .starts_with(&format!("POST /mattermost/api/v4/users/{BOT}/typing "))
    );
    assert!(
        call.headers
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&format!("Authorization: Bearer {TOKEN}")))
    );
    assert_eq!(call.body, json!({"channel_id":CHANNEL,"parent_id":ROOT}));
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn native_edit_patches_only_text_on_the_original_site_and_thread() {
    use crate::{PostedReply, format::render};

    tokio::time::timeout(Duration::from_secs(5), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mattermost/", listener.local_addr().unwrap());
        let bot = Mattermost::new(&endpoint, TOKEN, BOT).unwrap();
        let incoming = posted(&envelope(post(ROOT)), bot.api.as_str(), BOT).unwrap();
        let reply = PostedReply::new(
            &incoming,
            Receipt {
                message_id: REPLY.into(),
            },
        );
        let formatted = render(Provider::Mattermost, "**Done** @channel");
        let wrong_site = Mattermost::new("https://other.example", TOKEN, BOT).unwrap();
        assert_eq!(
            wrong_site
                .edit_formatted(&incoming, &reply, &formatted)
                .await,
            Err(Error::WrongDestination)
        );
        let expected = formatted.body().to_owned();
        let fixture = tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let response = json!({"id":REPLY,"channel_id":CHANNEL,"root_id":ROOT});
            let edit = http_call(&mut tcp, "200 OK", response).await;
            assert!(
                edit.line
                    .starts_with(&format!("PUT /mattermost/api/v4/posts/{REPLY}/patch "))
            );
            auth(&edit);
            assert_eq!(
                serde_json::from_slice::<Value>(&edit.body).unwrap(),
                json!({"message":expected})
            );
            assert!(!expected.contains("@channel"));
        });
        assert!(bot.supports_edits());
        bot.edit_formatted(&incoming, &reply, &formatted)
            .await
            .unwrap();
        fixture.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn file_only_post_and_native_file_reply_preserve_thread() {
    use crate::AttachmentChat;
    const FILE: &str = "ffffffffffffffffffffffffff";
    const UPLOADED: &str = "hhhhhhhhhhhhhhhhhhhhhhhhhh";
    tokio::time::timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}/mattermost/", listener.local_addr().unwrap());
        let fixture = tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let info = http_call(
                &mut tcp,
                "200 OK",
                json!({
                    "id":FILE, "post_id":POST, "name":"report.txt", "size":6
                }),
            )
            .await;
            auth(&info);
            assert!(
                info.line
                    .starts_with(&format!("GET /mattermost/api/v4/files/{FILE}/info "))
            );

            let (mut tcp, _) = listener.accept().await.unwrap();
            let download = http_call(&mut tcp, "200 OK", json!("test")).await;
            auth(&download);
            assert!(
                download
                    .line
                    .starts_with(&format!("GET /mattermost/api/v4/files/{FILE} "))
            );

            let (mut tcp, _) = listener.accept().await.unwrap();
            let upload = http_call(
                &mut tcp,
                "201 Created",
                json!({
                    "file_infos":[{"id":UPLOADED}]
                }),
            )
            .await;
            auth(&upload);
            assert!(upload.line.starts_with(&format!(
                "POST /mattermost/api/v4/files?channel_id={CHANNEL}&filename=report.txt "
            )));
            assert_eq!(upload.body, b"\"test\"");

            let (mut tcp, _) = listener.accept().await.unwrap();
            let reply = http_call(
                &mut tcp,
                "201 Created",
                json!({
                    "id":REPLY, "channel_id":CHANNEL, "root_id":ROOT
                }),
            )
            .await;
            auth(&reply);
            assert!(
                reply
                    .line
                    .starts_with("POST /mattermost/api/v4/posts?silent=true ")
            );
            let body: Value = serde_json::from_slice(&reply.body).unwrap();
            assert_eq!(
                body,
                json!({
                    "channel_id":CHANNEL,"root_id":ROOT,"message":"","file_ids":[UPLOADED]
                })
            );
        });
        let bot = Mattermost::new(&site, TOKEN, BOT).unwrap();
        let mut file_post = post(ROOT);
        file_post["message"] = json!("");
        file_post["file_ids"] = json!([FILE]);
        let event = posted(&envelope(file_post), bot.api.as_str(), BOT).unwrap();
        assert_eq!(event.thread_id(), Some(ROOT));
        let file = bot.receive_attachment(&event).await.unwrap().unwrap();
        assert_eq!(file.filename(), "report.txt");
        assert_eq!(file.bytes(), b"\"test\"");
        assert_eq!(
            bot.reply_with_attachment(&event, "", &file)
                .await
                .unwrap()
                .message_id,
            REPLY
        );
        fixture.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mattermost_approval_gateway_pins_issued_prompt_and_rechecks_exact_human() {
    use crate::access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    let worker = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        auth(&http_call(&mut tcp, "200 OK", json!({"id":BOT,"is_bot":true})).await);
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = accept_hdr_async(tcp, |request: &Request, response: Response| {
            assert_eq!(
                request.headers()["Authorization"],
                format!("Bearer {TOKEN}")
            );
            Ok(response)
        })
        .await
        .unwrap();
        ws.send(Frame::Text(
            json!({"event":"hello","broadcast":{"user_id":BOT}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        ws.send(Frame::Text(envelope(post(ROOT)).to_string().into()))
            .await
            .unwrap();
        let (mut tcp, _) = listener.accept().await.unwrap();
        let member = http_call(&mut tcp, "200 OK", json!({"id":USER,"delete_at":0})).await;
        assert!(
            member
                .line
                .starts_with(&format!("GET /api/v4/users/{USER} "))
        );
        auth(&member);
        let (mut tcp, _) = listener.accept().await.unwrap();
        let sent = http_call(
            &mut tcp,
            "201 Created",
            json!({"id":REPLY,"channel_id":CHANNEL,"root_id":ROOT,"user_id":BOT}),
        )
        .await;
        assert!(sent.line.starts_with("POST /api/v4/posts?silent=true "));
        auth(&sent);
        assert_eq!(
            serde_json::from_slice::<Value>(&sent.body).unwrap(),
            json!({"channel_id":CHANNEL,"root_id":ROOT,"message":"Approve this exact fixture?"})
        );
        for (kind, actor, emoji, broadcast) in [
            ("reaction_removed", USER, "white_check_mark", CHANNEL),
            ("reaction_added", BOT, "white_check_mark", CHANNEL),
            ("reaction_added", USER, "confetti", CHANNEL),
            ("reaction_added", USER, "white_check_mark", ROOT),
            ("reaction_added", USER, "white_check_mark", CHANNEL),
            ("reaction_added", USER, "x", CHANNEL),
        ] {
            let value = json!({"user_id":actor,"post_id":REPLY,"emoji_name":emoji,
                "create_at":1200,"delete_at":0,"remote_id":"","channel_id":CHANNEL});
            ws.send(Frame::Text(json!({"event":kind,"broadcast":{"channel_id":broadcast},"data":{"reaction":value.to_string()}}).to_string().into())).await.unwrap();
        }
        let (mut tcp, _) = listener.accept().await.unwrap();
        auth(&http_call(&mut tcp, "200 OK", json!({"id":USER,"delete_at":0})).await);
        let (mut tcp, _) = listener.accept().await.unwrap();
        auth(
            &http_call(
                &mut tcp,
                "200 OK",
                json!({"id":USER,"delete_at":0,"is_bot":true}),
            )
            .await,
        );
    });
    let mm = Mattermost::new(&site, TOKEN, BOT).unwrap();
    let fixture = async {
        let mut stream = mm.connect_with_approval_reactions().await.unwrap();
        let MattermostApprovalEvent::Message(to) = stream.next_event().await.unwrap() else {
            panic!("expected message")
        };
        let rule = AccessRule {
            provider: Provider::Mattermost,
            conversation: CHANNEL,
            context: ContextScope::Thread(ROOT),
            sender: SenderScope::Exact(USER),
            interaction: Interaction::Approval,
        };
        let allowed = [rule];
        let policy = AccessPolicy::new(&allowed);
        let commands = [AccessRule {
            interaction: Interaction::Command,
            ..rule
        }];
        assert!(
            mm.post_reaction_approval(&to, "Should not send", &AccessPolicy::new(&commands))
                .await
                .is_err()
        );
        let pending = mm
            .post_reaction_approval(&to, "Approve this exact fixture?", &policy)
            .await
            .unwrap();
        let MattermostApprovalEvent::Reaction(first) = stream.next_event().await.unwrap() else {
            panic!("expected reaction")
        };
        assert_eq!(first.post_id(), pending.post_id());
        assert_eq!(first.occurred_at_millis(), 1200);
        let wrong = [AccessRule {
            context: ContextScope::Main,
            ..rule
        }];
        assert!(
            mm.admit_approval_reaction(&pending, &first, &AccessPolicy::new(&wrong))
                .await
                .is_err()
        );
        let other = Mattermost::new("https://other.example", TOKEN, BOT).unwrap();
        assert!(
            other
                .admit_approval_reaction(&pending, &first, &policy)
                .await
                .is_err()
        );
        let result = mm.admit_approval_reaction(&pending, &first, &policy).await;
        assert_eq!(result, Ok(MattermostApprovalDecision::Approve));
        let MattermostApprovalEvent::Reaction(second) = stream.next_event().await.unwrap() else {
            panic!("expected reaction")
        };
        assert_eq!(
            mm.admit_approval_reaction(&pending, &second, &policy).await,
            Err(Error::WrongDestination)
        );
        worker.await.unwrap();
    };
    tokio::time::timeout(Duration::from_secs(8), fixture)
        .await
        .unwrap();
}

#[tokio::test]
async fn automatic_turn_keeps_mattermost_main_and_thread_posts_in_the_source_context() {
    use crate::{
        AgentEvent, ToolDisplay, ToolUpdate, Turn, format::ToolStatus, test_support::server,
    };

    for root in ["", ROOT] {
        let (url, calls) = server(vec![
            (
                201,
                "",
                json!({"id":REPLY,"channel_id":CHANNEL,"root_id":root}).to_string(),
            ),
            (
                200,
                "",
                json!({"id":REPLY,"channel_id":CHANNEL,"root_id":root}).to_string(),
            ),
            (
                201,
                "",
                json!({"id":"ffffffffffffffffffffffffff","channel_id":CHANNEL,"root_id":root})
                    .to_string(),
            ),
        ]);
        let bot = Mattermost::new(&url, TOKEN, BOT).unwrap();
        let event = posted(&envelope(post(root)), bot.api.as_str(), BOT).unwrap();
        let mut turn = Turn::new(&bot, &event, ToolDisplay::default());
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
            assert!(post.request.starts_with("POST /api/v4/posts?"));
            assert_eq!(post.body["root_id"], root);
        }
        assert!(
            update
                .request
                .starts_with(&format!("PUT /api/v4/posts/{REPLY}/patch "))
        );
        assert!(update.body.get("root_id").is_none());
        assert!(calls.try_recv().is_err());
    }
}
