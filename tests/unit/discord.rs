use super::*;
use crate::test_support::server;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{WebSocketStream, accept_async};

fn event(mid: &str, guild: bool) -> Value {
    let mut event = json!({
        "id":mid,"type":0,"channel_id":"300","content":"ping",
        "author":{"id":"200","bot":false}
    });
    if guild {
        event["guild_id"] = json!("900");
    }
    event
}

#[tokio::test]
async fn typing_uses_original_discord_channel_and_accepts_empty_204() {
    use crate::{Typing, TypingOutcome};
    let (url, calls) = server(vec![(204, "", "".into())]);
    let mut bot = Discord::new("mock.bot.token", "100").unwrap();
    bot.api = url.clone();
    let mut other = Discord::new("mock.bot.token", "200").unwrap();
    other.api = url;
    let msg = message(&event("400", true), "100", Scope::DirectAndGuildMessages).unwrap();
    assert_eq!(other.typing(&msg).await, Err(Error::WrongDestination));
    assert_eq!(bot.typing(&msg).await, Ok(TypingOutcome::Sent));
    let call = calls.recv().unwrap();
    assert!(call.request.starts_with("POST /channels/300/typing "));
    assert!(
        call.headers
            .iter()
            .any(|h| h.eq_ignore_ascii_case("Authorization: Bot mock.bot.token"))
    );
    assert!(call.body.is_null());
    assert!(calls.try_recv().is_err());
}

#[test]
fn ignores_unroutable_and_nonhuman_events() {
    let sample = event("400", false);
    assert!(message(&sample, "100", Scope::DirectMessages).is_some());
    assert!(message(&event("400", true), "100", Scope::DirectMessages).is_none());
    assert!(message(&sample, "200", Scope::DirectMessages).is_none());
    for (pointer, value) in [
        ("/author/bot", json!(true)),
        ("/content", json!(" ")),
        ("/channel_id", json!("300/other")),
        ("/type", json!(7)),
    ] {
        let mut invalid = sample.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        assert!(message(&invalid, "100", Scope::DirectMessages).is_none());
    }
    let mut webhook = sample;
    webhook["webhook_id"] = json!("501");
    assert!(message(&webhook, "100", Scope::DirectMessages).is_none());
}

#[tokio::test]
async fn live_gateway_to_one_exact_rest_reply() {
    use crate::{access::ContextScope, commands::connector_fixture::*};
    let (api, request) = server(vec![
        (
            200,
            "",
            json!({"id":"300","guild_id":"900","type":11,"parent_id":"299"}).to_string(),
        ),
        (201, "", json!({"id":"500"}).to_string()),
    ]);
    let mut discord = Discord::new("mock.bot.token", "100").unwrap();
    discord.api = api;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (heartbeat, acknowledged) = tokio::sync::oneshot::channel();
    let gateway = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut peer = accept_async(tcp).await.unwrap();
        peer.send(Frame::Text(
            json!({"op":10,"d":{"heartbeat_interval":1500}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let identify: Value =
            serde_json::from_str(peer.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(identify["op"], 2);
        assert_eq!(identify["d"]["token"], "mock.bot.token");
        assert_eq!(
            identify["d"]["intents"],
            DIRECT_MESSAGES | GUILD_MESSAGES | MESSAGE_CONTENT
        );
        let mut robot = event("398", true);
        robot["author"]["bot"] = json!(true);
        let mut command = event("400", true);
        command["content"] = json!(TEXT);
        for packet in [
            json!({"op":0,"s":1,"t":"MESSAGE_CREATE","d":event("397",true)}),
            json!({"op":0,"s":2,"t":"READY","d":{"user":{"id":"100"}}}),
            json!({"op":0,"s":3,"t":"MESSAGE_CREATE","d":robot}),
            json!({"op":0,"s":4,"t":"MESSAGE_CREATE","d":command}),
            json!({"op":1,"d":null}),
        ] {
            peer.send(Frame::Text(packet.to_string().into()))
                .await
                .unwrap();
        }
        loop {
            let frame = peer.next().await.unwrap().unwrap();
            let packet: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert_eq!(packet["op"], 1);
            peer.send(Frame::Text(json!({"op":11}).to_string().into()))
                .await
                .unwrap();
            if packet["d"] == 4 {
                break;
            }
        }
        heartbeat.send(()).unwrap();
        let _ = peer.next().await;
    });
    let mut connection = discord
        .connect_to(&url, Scope::DirectAndGuildMessages)
        .await
        .unwrap();
    let mut msg = tokio::time::timeout(Duration::from_secs(5), connection.next_message())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(msg.provider(), Provider::Discord);
    assert_eq!(msg.event_id(), "400");
    assert_eq!(msg.conversation_id(), "300"); // thread channel, not its parent
    assert_eq!(msg.sender_id(), "200");
    discord.resolve_context(&mut msg).await.unwrap();
    assert_command(
        &msg,
        Provider::Discord,
        "300",
        ContextScope::Thread("300"),
        "200",
    );
    assert_eq!(
        discord
            .reply(&msg, "@everyone pong https://example.com")
            .await
            .unwrap()
            .message_id,
        "500"
    );
    assert_eq!(
        Discord::new("other.token", "101")
            .unwrap()
            .reply(&msg, "no")
            .await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        discord.reply(&msg, &"😀".repeat(1001)).await,
        Err(Error::TextLimit)
    );
    tokio::time::timeout(Duration::from_secs(5), acknowledged)
        .await
        .unwrap()
        .unwrap();
    let context = request.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(context.request.starts_with("GET /channels/300 "));
    let sent = request.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(sent.request.starts_with("POST /channels/300/messages "));
    assert!(
        sent.headers
            .iter()
            .any(|line| line.eq_ignore_ascii_case("authorization: Bot mock.bot.token"))
    );
    assert_eq!(sent.body["content"], "@everyone pong https://example.com");
    assert_eq!(
        sent.body["allowed_mentions"],
        json!({"parse":[],"replied_user":false})
    );
    assert_eq!(sent.body["flags"], 4);
    assert_eq!(
        sent.body["message_reference"],
        json!({
            "message_id":"400","channel_id":"300","fail_if_not_exists":true
        })
    );
    drop(connection);
    tokio::time::timeout(Duration::from_secs(5), gateway)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn missing_ack_and_wrong_identity_terminate_connection() {
    for ready_id in ["101", "100"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let peer = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut peer = accept_async(tcp).await.unwrap();
            peer.send(Frame::Text(
                json!({"op":10,"d":{"heartbeat_interval":200}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            let _ = peer.next().await;
            peer.send(Frame::Text(
                json!({"op":0,"s":1,"t":"READY","d":{"user":{"id":ready_id}}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            while peer.next().await.is_some_and(|frame| frame.is_ok()) {}
        });
        let discord = Discord::new("mock.bot.token", "100").unwrap();
        let mut connection = discord
            .connect_to(&url, Scope::DirectMessages)
            .await
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), connection.next_message())
            .await
            .unwrap();
        assert_eq!(
            result.unwrap_err(),
            if ready_id == "100" {
                Error::GatewayTimeout
            } else {
                Error::Authentication
            }
        );
        assert!(matches!(
            (ready_id, connection.take_recovery()),
            ("100", Some(Recovery::Gap)) | ("101", Some(Recovery::Stop))
        ));
        drop(connection);
        tokio::time::timeout(Duration::from_secs(5), peer)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn rejected_reply_never_falls_back_or_retries() {
    let event = message(&event("400", false), "100", Scope::DirectMessages).unwrap();
    for (status, header, expected) in [
        (404, "", Error::Rejected(404)),
        (
            429,
            "Retry-After: 1.25\r\n",
            Error::RateLimited {
                retry_after_seconds: Some(2),
            },
        ),
    ] {
        let (api, request) = server(vec![(status, header, "{}".into())]);
        let mut connector = Discord::new("mock.bot.token", "100").unwrap();
        connector.api = api;
        assert_eq!(
            crate::Chat::respond_quoted(&connector, &event, "pong")
                .await
                .unwrap_err(),
            expected
        );
        let posted = request.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(posted.body["message_reference"]["message_id"], "400");
        assert_eq!(posted.body["message_reference"]["fail_if_not_exists"], true);
        assert_eq!(posted.body["allowed_mentions"]["replied_user"], false);
        assert!(request.try_recv().is_err());
    }
}

#[tokio::test]
async fn full_queue_is_reported_without_dropping_old_messages() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut peer = accept_async(tcp).await.unwrap();
        peer.send(Frame::Text(
            json!({"op":10,"d":{"heartbeat_interval":15000}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let _ = peer.next().await;
        peer.send(Frame::Text(recoverable_ready().to_string().into()))
            .await
            .unwrap();
        for n in 0..=QUEUE_CAPACITY {
            peer.send(Frame::Text(
                json!({"op":0,"s":n+2,"t":"MESSAGE_CREATE","d":event(&(n+400).to_string(), false)})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        }
    });
    let discord = Discord::new("mock.bot.token", "100").unwrap();
    let mut connection = discord
        .connect_to(&url, Scope::DirectMessages)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        peer.await.unwrap();
        while !connection.driver.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        for n in 0..QUEUE_CAPACITY {
            assert_eq!(
                connection.next_message().await.unwrap().event_id(),
                (n + 400).to_string()
            );
        }
        assert_eq!(
            connection.next_message().await.unwrap_err(),
            Error::GatewayBackpressure
        );
        let Some(Recovery::Resume(ticket)) = connection.take_recovery() else {
            panic!("expected recovery after a full queue");
        };
        // Replay must start before the message that could not be queued.
        assert_eq!(
            ticket.checkpoint.unwrap().sequence,
            (QUEUE_CAPACITY + 1) as u64
        );
    })
    .await
    .unwrap();
}

fn recoverable_ready() -> Value {
    json!({
        "op":0,"s":1,"t":"READY","d":{
            "user":{"id":"100"},"session_id":"fixture-session",
            "resume_gateway_url":"wss://gateway-us-east1-b.discord.gg",
        }
    })
}

type Peer = WebSocketStream<TcpStream>;

async fn packet(peer: &mut Peer, value: Value) {
    peer.send(Frame::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn handshake(listener: &TcpListener) -> (Peer, Value) {
    let (tcp, _) = listener.accept().await.unwrap();
    let mut peer = accept_async(tcp).await.unwrap();
    packet(&mut peer, json!({"op":10,"d":{"heartbeat_interval":15000}})).await;
    let frame = peer.next().await.unwrap().unwrap();
    let action = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    (peer, action)
}

#[test]
fn resume_url_is_confined_to_discord_gateway_hosts() {
    assert_eq!(
        resume_endpoint("wss://gateway-us-east1-b.discord.gg?compress=zlib-stream"),
        Some("wss://gateway-us-east1-b.discord.gg/?v=10&encoding=json".into())
    );
    for host in [
        "ws://gateway.discord.gg",
        "wss://gateway.discord.gg.invalid",
        "wss://gateway-other.discord.gg.invalid",
        "wss://gateway.discord.gg@evil.invalid",
        "wss://user@gateway.discord.gg",
        "wss://gateway.discord.gg:444",
        "wss://gateway.discord.gg/path",
        "wss://not-gateway.discord.gg",
        "wss://127.0.0.1/",
    ] {
        assert_eq!(resume_endpoint(host), None, "{host}");
    }
}

#[tokio::test]
async fn explicit_resume_replays_then_reports_gap_and_never_identifies_for_the_caller() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}", listener.local_addr().unwrap());
        let (finish, allow_resume) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut initial, action) = handshake(&listener).await;
            assert_eq!(action["op"], 2);
            packet(&mut initial, recoverable_ready()).await;
            packet(&mut initial, json!({"op":0,"s":2,"t":"MESSAGE_CREATE","d":event("400",false)})).await;
            packet(&mut initial, json!({"op":9,"d":true})).await;

            let (mut resume, action) = handshake(&listener).await;
            assert_eq!(action, json!({"op":6,"d":{"token":"mock.bot.token","session_id":"fixture-session","seq":2}}));
            packet(&mut resume, json!({"op":0,"s":2,"t":"MESSAGE_CREATE","d":event("400",false)})).await;
            packet(&mut resume, json!({"op":0,"s":3,"t":"MESSAGE_CREATE","d":event("401",false)})).await;
            allow_resume.await.unwrap();
            packet(&mut resume, json!({"op":0,"s":4,"t":"RESUMED","d":{}})).await;
            packet(&mut resume, json!({"op":0,"s":5,"t":"MESSAGE_CREATE","d":event("402",false)})).await;
            packet(&mut resume, json!({"op":7,"d":null})).await;

            let (mut invalid, action) = handshake(&listener).await;
            assert_eq!(action["op"], 6);
            assert_eq!(action["d"]["seq"], 5);
            packet(&mut invalid, json!({"op":9,"d":false})).await;
            // The subsequent IDENTIFY only happens after the application
            // observes the gap and explicitly calls connect again.
            let (mut fresh, action) = handshake(&listener).await;
            assert_eq!(action["op"], 2);
            packet(&mut fresh, recoverable_ready()).await;
        });
        let discord = Discord::new("mock.bot.token", "100").unwrap();
        let mut initial = discord.connect_to(&endpoint, Scope::DirectMessages).await.unwrap();
        assert_eq!(initial.resume_status(), ResumeStatus::NotAttempted);
        assert!(initial.take_recovery().is_none());
        assert_eq!(initial.next_message().await.unwrap().event_id(), "400");
        assert_eq!(initial.next_message().await.unwrap_err(), Error::GatewayClosed(None));
        let Some(Recovery::Resume(mut ticket)) = initial.take_recovery() else {
            panic!("expected resume ticket");
        };
        assert!(initial.take_recovery().is_none());
        let different_connector = Discord::new("mock.bot.token", "100").unwrap();
        assert!(matches!(different_connector.resume(&mut ticket).await, Err(Error::WrongDestination)));
        let mut replay = discord.resume_to(&mut ticket, Some(&endpoint)).await.unwrap();
        assert!(matches!(discord.resume(&mut ticket).await, Err(Error::Configuration)));
        assert_eq!(replay.next_message().await.unwrap().event_id(), "401");
        assert_eq!(replay.resume_status(), ResumeStatus::Replaying);
        finish.send(()).unwrap();
        assert_eq!(replay.next_message().await.unwrap().event_id(), "402");
        assert_eq!(replay.resume_status(), ResumeStatus::Resumed);
        assert_eq!(replay.next_message().await.unwrap_err(), Error::GatewayClosed(None));
        let Some(Recovery::Resume(mut ticket)) = replay.take_recovery() else {
            panic!("expected second resume ticket");
        };
        let mut invalid = discord.resume_to(&mut ticket, Some(&endpoint)).await.unwrap();
        assert_eq!(invalid.next_message().await.unwrap_err(), Error::GatewayClosed(None));
        assert!(matches!(invalid.take_recovery(), Some(Recovery::Gap)));
        drop(discord.connect_to(&endpoint, Scope::DirectMessages).await.unwrap());
        server.await.unwrap();
    }).await.unwrap();
}

#[tokio::test]
async fn native_edit_updates_only_the_app_reply_in_its_original_channel() {
    use crate::{PostedReply, format::render};

    let (api, calls) = server(vec![(
        200,
        "",
        json!({"id":"500","channel_id":"300"}).to_string(),
    )]);
    let mut discord = Discord::new("mock.bot.token", "100").unwrap();
    discord.api = api;
    let incoming = message(&event("400", false), "100", Scope::DirectMessages).unwrap();
    let different = message(&event("401", false), "100", Scope::DirectMessages).unwrap();
    let reply = PostedReply::new(
        &incoming,
        Receipt {
            message_id: "500".into(),
        },
    );
    let formatted = render(Provider::Discord, "**Done** @everyone");
    assert!(discord.supports_edits());
    assert_eq!(
        discord.edit_formatted(&different, &reply, &formatted).await,
        Err(Error::WrongDestination)
    );
    discord
        .edit_formatted(&incoming, &reply, &formatted)
        .await
        .unwrap();
    let call = calls.recv().unwrap();
    assert!(
        call.request
            .starts_with("PATCH /channels/300/messages/500 ")
    );
    assert_eq!(
        call.body,
        json!({
            "content": formatted.body(),
            "flags": 4,
            "allowed_mentions": {"parse": [], "replied_user": false}
        })
    );
    assert!(
        call.headers
            .iter()
            .any(|header| header.eq_ignore_ascii_case("Authorization: Bot mock.bot.token"))
    );
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn classifies_guild_channels_without_inheriting_parent_access() {
    use crate::{
        ChatContext,
        access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
    };
    let (url, requests) = server(vec![
        (
            200,
            "",
            json!({"id":"300","guild_id":"900","type":0}).to_string(),
        ),
        (
            200,
            "",
            json!({"id":"301","guild_id":"900","type":11,"parent_id":"300"}).to_string(),
        ),
        (
            200,
            "",
            json!({"id":"301","guild_id":"901","type":11,"parent_id":"300"}).to_string(),
        ),
    ]);
    let mut bot = Discord::new("fixture.token", "100").unwrap();
    bot.api = url;
    let mut main_event = event("400", true);
    main_event["content"] = json!("");
    main_event["attachments"] = json!([{
        "id": "800", "filename":"report.txt","size":4,
        "url":"https://cdn.discordapp.com/attachments/300/800/report.txt?hm=fixture"
    }]);
    let mut thread_event = main_event.clone();
    thread_event["id"] = json!("401");
    thread_event["channel_id"] = json!("301");
    thread_event["attachments"][0]["url"] =
        json!("https://cdn.discordapp.com/attachments/301/800/report.txt?hm=fixture");
    let mut main = message(&main_event, "100", Scope::DirectAndGuildMessages).unwrap();
    let mut thread = message(&thread_event, "100", Scope::DirectAndGuildMessages).unwrap();
    let main_rules = [AccessRule {
        provider: Provider::Discord,
        conversation: "300",
        context: ContextScope::Main,
        sender: SenderScope::Exact("200"),
        interaction: Interaction::Attachment,
    }];
    let thread_rules = [AccessRule {
        provider: Provider::Discord,
        conversation: "301",
        context: ContextScope::Thread("301"),
        ..main_rules[0]
    }];
    let main_only = AccessPolicy::new(&main_rules);
    let thread_only = AccessPolicy::new(&thread_rules);
    assert_eq!(thread.context(), ChatContext::Unknown);
    assert!(!thread_only.allows(&thread, Interaction::Attachment));
    bot.resolve_context(&mut main).await.unwrap();
    bot.resolve_context(&mut thread).await.unwrap();
    assert_eq!(main.context(), ChatContext::Main);
    assert_eq!(thread.context(), ChatContext::Thread("301"));
    assert_eq!(thread.parent_conversation_id(), Some("300"));
    assert!(main_only.allows(&main, Interaction::Attachment));
    assert!(thread_only.allows(&thread, Interaction::Attachment));
    assert!(!main_only.allows(&thread, Interaction::Attachment));
    assert!(!thread_only.allows(&main, Interaction::Attachment));
    assert!(!thread_only.allows(&thread, Interaction::Approval));
    assert_eq!(bot.resolve_context(&mut thread).await, Err(Error::Payload));
    assert_eq!(thread.context(), ChatContext::Unknown);
    assert!(thread.parent_conversation_id().is_none());
    for route in [
        "GET /channels/300 ",
        "GET /channels/301 ",
        "GET /channels/301 ",
    ] {
        assert!(requests.recv().unwrap().request.starts_with(route));
    }
    assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn guild_command_gateway_to_one_private_acknowledgement() {
    const GUILD: &str = "900";
    let (api, requests) = server(vec![(204, "", String::new())]);
    let mut bot = Discord::new("mock.bot", "100").unwrap();
    bot.api = api;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(tcp).await.unwrap();
        let hello = json!({"op":10,"d":{"heartbeat_interval":60000}});
        socket
            .send(Frame::Text(hello.to_string().into()))
            .await
            .unwrap();
        let frame = socket.next().await.unwrap().unwrap();
        let identify: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert_eq!(identify["op"], 2);
        let ready = json!({"op":0,"s":1,"t":"READY","d":{"user":{"id":"100"}}});
        socket
            .send(Frame::Text(ready.to_string().into()))
            .await
            .unwrap();
        let interaction = |seq: u64, guild: &str| {
            json!({
                "op":0, "s":seq, "t":"INTERACTION_CREATE",
                "d":{"id":"123456","application_id":"100","type":2,"token":"synthetic-token",
                    "guild_id":guild,"channel_id":"712","member":{"user":{"id":"999","bot":false}},
                    "data":{"id":"812","name":"reasoning","type":1}}
            })
        };
        socket
            .send(Frame::Text(interaction(2, "901").to_string().into()))
            .await
            .unwrap();
        let mut conflict = interaction(3, GUILD);
        conflict["d"]["id"] = json!("123457");
        conflict["d"]["channel"] = json!({"id":"713","type":11});
        socket
            .send(Frame::Text(conflict.to_string().into()))
            .await
            .unwrap();
        let mut malformed = interaction(4, GUILD);
        malformed["d"]["id"] = json!("123458");
        malformed["d"]["channel_id"] = json!("invalid");
        malformed["d"]["channel"] = json!({"id":"712","type":11});
        socket
            .send(Frame::Text(malformed.to_string().into()))
            .await
            .unwrap();
        let mut channel_only = interaction(5, GUILD);
        channel_only["d"]
            .as_object_mut()
            .unwrap()
            .remove("channel_id");
        channel_only["d"]["channel"] = json!({"id":"712","type":11});
        socket
            .send(Frame::Text(channel_only.to_string().into()))
            .await
            .unwrap();
        let mut legacy_only = interaction(6, GUILD);
        legacy_only["d"]["id"] = json!("123459");
        socket
            .send(Frame::Text(legacy_only.to_string().into()))
            .await
            .unwrap();
        socket.close(None).await.unwrap();
    });
    let mut gateway = bot
        .connect_with_commands_to(&ws_url, Scope::DirectMessages, Some(GUILD))
        .await
        .unwrap();
    let GatewayEvent::ApplicationCommand(event) = gateway.next_event().await.unwrap() else {
        panic!("expected typed application command");
    };
    assert_eq!(
        (
            event.id(),
            event.guild_id(),
            event.actor_id(),
            event.channel_id(),
            event.command_id(),
            event.name()
        ),
        ("123456", GUILD, "999", "712", "812", "reasoning")
    );
    assert!(requests.try_recv().is_err());
    bot.acknowledge_guild_command(event, "Depth confirmed.")
        .await
        .unwrap();
    let request = requests.recv().unwrap();
    assert_eq!(
        request.request.trim(),
        "POST /interactions/123456/synthetic-token/callback HTTP/1.1"
    );
    assert_eq!(
        request.body,
        json!({"type":4,"data":{"content":"Depth confirmed.","flags":64,"allowed_mentions":{"parse":[]}}})
    );
    assert!(
        !request
            .headers
            .iter()
            .any(|h| h.to_ascii_lowercase().starts_with("authorization:"))
    );
    let GatewayEvent::ApplicationCommand(legacy) = gateway.next_event().await.unwrap() else {
        panic!("expected legacy flat channel ID");
    };
    assert_eq!((legacy.id(), legacy.channel_id()), ("123459", "712"));
    assert!(gateway.next_event().await.is_err());
    peer.await.unwrap();
}

#[tokio::test]
async fn discord_approval_reactions_require_verified_gateway_and_exact_pending_prompt() {
    use crate::access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope};

    let (api, requests) = server(vec![
        (
            200,
            "",
            json!({"id":"301","guild_id":"901","type":11,"parent_id":"300"}).to_string(),
        ),
        (
            200,
            "",
            json!({"id":"765","channel_id":"301","guild_id":"901","author":{"id":"100"}})
                .to_string(),
        ),
        (204, "", String::new()),
        (204, "", String::new()),
    ]);
    let mut bot = Discord::new("fixture.token", "100").unwrap();
    bot.api = api;
    let mut input = event("410", true);
    input["guild_id"] = json!("901");
    input["channel_id"] = json!("301");
    let mut origin = message(&input, "100", Scope::DirectAndGuildMessages).unwrap();
    bot.resolve_context(&mut origin).await.unwrap();
    let rule = AccessRule {
        provider: Provider::Discord,
        conversation: "301",
        context: ContextScope::Thread("301"),
        sender: SenderScope::Exact("200"),
        interaction: Interaction::Approval,
    };
    let rules = [rule];
    let policy = AccessPolicy::new(&rules);
    assert!(matches!(
        bot.post_reaction_approval(&origin, "Proceed?", &AccessPolicy::default())
            .await,
        Err(Error::WrongDestination)
    ));
    let pending = bot
        .post_reaction_approval(&origin, "Proceed?", &policy)
        .await
        .unwrap();
    assert_eq!(pending.post_id(), "765");
    assert!(
        requests
            .recv()
            .unwrap()
            .request
            .starts_with("GET /channels/301 ")
    );
    let posted = requests.recv().unwrap();
    assert!(posted.request.starts_with("POST /channels/301/messages "));
    assert_eq!(posted.body["message_reference"]["message_id"], "410");
    assert_eq!(posted.body["allowed_mentions"]["parse"], json!([]));
    for emoji in ["%E2%9C%85", "%E2%9D%8C"] {
        let route = format!("PUT /channels/301/messages/765/reactions/{emoji}/@me ");
        assert!(requests.recv().unwrap().request.starts_with(&route));
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(tcp).await.unwrap();
        async fn frame(socket: &mut tokio_tungstenite::WebSocketStream<TcpStream>, value: Value) {
            socket
                .send(Frame::Text(value.to_string().into()))
                .await
                .unwrap();
        }
        frame(
            &mut socket,
            json!({"op":10,"d":{"heartbeat_interval":60000}}),
        )
        .await;
        let raw = socket.next().await.unwrap().unwrap();
        let identify: Value = serde_json::from_str(raw.to_text().unwrap()).unwrap();
        assert_eq!(
            identify["d"]["intents"].as_u64().unwrap() & GUILD_MESSAGE_REACTIONS,
            GUILD_MESSAGE_REACTIONS
        );
        frame(
            &mut socket,
            json!({"op":0,"s":1,"t":"READY","d":{"user":{"id":"100"},"application":{"id":"100"}}}),
        )
        .await;
        let mut base = json!({"guild_id":"901","channel_id":"301","message_id":"765","user_id":"200",
            "member":{"user":{"id":"200","bot":false}},"message_author_id":"100",
            "emoji":{"id":null,"name":"✅"},"type":0,"burst":false});
        frame(
            &mut socket,
            json!({"op":0,"s":2,"t":"MESSAGE_REACTION_REMOVE","d":base}),
        )
        .await;
        for (seq, key, value) in [
            (3, "guild_id", json!("902")),
            (4, "emoji", json!({"id":"655","name":"✅"})),
            (5, "member", json!({"user":{"id":"200","bot":true}})),
            (6, "emoji", json!({"id":null,"name":"➕"})),
            (7, "channel_id", json!("300")),
            (8, "message_id", json!("766")),
            (9, "user_id", json!("201")),
        ] {
            let mut d = base.clone();
            d[key] = value;
            if key == "user_id" {
                d["member"]["user"]["id"] = json!("201");
            }
            frame(
                &mut socket,
                json!({"op":0,"s":seq,"t":"MESSAGE_REACTION_ADD","d":d}),
            )
            .await;
        }
        frame(
            &mut socket,
            json!({"op":0,"s":10,"t":"MESSAGE_REACTION_ADD","d":base}),
        )
        .await;
        base["emoji"]["name"] = json!("❌");
        frame(
            &mut socket,
            json!({"op":0,"s":11,"t":"MESSAGE_REACTION_ADD","d":base}),
        )
        .await;
        socket.close(None).await.unwrap();
    });

    let mut gateway = bot
        .connect_controls_to(&ws_url, Scope::DirectMessages, None, Some("901"))
        .await
        .unwrap();
    for expected in [
        None,
        None,
        None,
        Some(DiscordApprovalDecision::Approve),
        Some(DiscordApprovalDecision::Deny),
    ] {
        let GatewayEvent::ApprovalReaction(reaction) = gateway.next_event().await.unwrap() else {
            panic!("a native reaction must not become an ordinary message");
        };
        assert_eq!(pending.admit(&reaction, &policy).ok(), expected);
        assert!(pending.admit(&reaction, &AccessPolicy::default()).is_err());
        let main_rules = [AccessRule {
            context: ContextScope::Main,
            ..rule
        }];
        assert!(
            pending
                .admit(&reaction, &AccessPolicy::new(&main_rules))
                .is_err()
        );
    }
    assert!(gateway.next_event().await.is_err());
    peer.await.unwrap();
}
