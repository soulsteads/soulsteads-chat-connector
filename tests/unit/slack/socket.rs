use super::*;
use crate::{
    ChatContext, Provider,
    access::{AccessRule, ContextScope, Interaction, SenderScope},
    commands::CommandSpec,
};
use axum::{Router, http::HeaderMap, routing::post};
use std::collections::HashSet;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{WebSocketStream, accept_async};

const SPEC: CommandSpec<'static> = CommandSpec {
    name: "reasoning",
    description: "Choose reasoning",
};
const RULE: AccessRule<'static> = AccessRule {
    provider: Provider::Slack,
    conversation: "C123",
    context: ContextScope::Main,
    sender: SenderScope::Exact("U456"),
    interaction: Interaction::Command,
};

fn slash(envelope_id: &str, trigger: &str, accepts: bool) -> Value {
    json!({"type":"slash_commands","envelope_id":envelope_id,"accepts_response_payload":accepts,
        "payload":{"team_id":"T123","channel_id":"C123","user_id":"U456","command":"/reasoning",
            "text":"high + quiet","trigger_id":trigger,"response_url":"https://secret.invalid/opaque",
            "token":"obsolete-fixture-token" }})
}

#[tokio::test]
async fn socket_keeps_native_commands_and_messages_on_one_connection() {
    timeout(Duration::from_secs(6), async {
        let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!(
            "ws://{}/link/?ticket=fixture",
            ws_listener.local_addr().unwrap()
        );
        let expected = endpoint.clone();
        let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", http_listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(
                http_listener,
                Router::new().route(
                    "/api/apps.connections.open",
                    post(move |headers: HeaderMap| {
                        let endpoint = endpoint.clone();
                        async move {
                            assert_eq!(headers[header::AUTHORIZATION], "Bearer xapp-1-fixture");
                            assert_eq!(
                                headers[header::CONTENT_TYPE],
                                "application/x-www-form-urlencoded"
                            );
                            axum::Json(json!({"ok":true,"url":endpoint}))
                        }
                    }),
                ),
            )
            .await
            .unwrap();
        });
        let socket_server = tokio::spawn(async move {
            let (tcp, _) = ws_listener.accept().await.unwrap();
            let mut wire = accept_async(tcp).await.unwrap();
            let mut wrong_team = slash("bad-team", "trigger-1", true);
            wrong_team["payload"]["team_id"] = json!("T999");
            let mut wrong_app = slash("bad-app", "trigger-2", true);
            wrong_app["payload"]["api_app_id"] = json!("A999");
            let mut wrong_actor = slash("bad-actor", "trigger-3", true);
            wrong_actor["payload"]["user_id"] = json!("U999");
            let mut thread = slash("bad-thread", "trigger-4", true);
            thread["payload"]["thread_ts"] = json!("1234.000001");
            let mut message = json!({"type":"events_api","envelope_id":"message-1","payload":{
                "type":"event_callback","team_id":"T123","api_app_id":"A123","event_id":"Ev123",
                "event":{"type":"message","channel":"C123","user":"U456","text":"normal message",
                    "ts":"1234.000020","thread_ts":"1234.000001"}}});
            message["accepts_response_payload"] = json!(false);

            wire.send(Frame::Text(
                json!({"type":"hello","connection_info":{"app_id":"A123"}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            for (inbound, private) in [
                (wrong_team, false),
                (wrong_app, false),
                (wrong_actor, false),
                (thread, false),
                (
                    slash("f8c98967-9cd3-4913-9d48-b9f6c27c1010", "accepted-1", true),
                    true,
                ),
                (
                    slash("ab646830-35b1-4935-b8d8-9f3c3dafd111", "accepted-1", true),
                    false,
                ),
                (slash("empty-ack", "accepted-2", false), false),
                (message, false),
            ] {
                wire.send(Frame::Text(inbound.to_string().into()))
                    .await
                    .unwrap();
                let ack: Value =
                    serde_json::from_str(wire.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                if private {
                    assert_eq!(
                        ack,
                        json!({"envelope_id":inbound["envelope_id"],"payload":{
                            "response_type":"ephemeral","text":"Reasoning high","mrkdwn":false
                        }})
                    );
                } else {
                    assert_eq!(ack, json!({"envelope_id":inbound["envelope_id"]}));
                }
            }
            wire.send(Frame::Text(
                json!({"type":"disconnect","reason":"refresh_requested"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        });

        let mut slack = Slack::new("xoxb-fixture-bot", "fixture-secret", "T123", "A123").unwrap();
        slack.origin = origin;
        // Only the test bypasses the production TLS/host check. HTTP discovery
        // and WebSocket framing/hello follow the actual reader/writer methods.
        let url = slack.open_socket_url("xapp-1-fixture").await.unwrap();
        assert_eq!(url.as_str(), expected);
        assert!(!is_slack_socket(&url));
        let mut socket = slack.open_socket(url.as_str()).await.unwrap();
        let specs = [SPEC];
        let catalog = CommandCatalog::new(&specs).unwrap();
        let rules = [RULE];
        let policy = AccessPolicy::new(&rules);
        let mut seen = HashSet::new();
        let mut appeals = 0;
        let mut decide = |command: &SlackSlashCommand<'_>| {
            appeals += 1;
            assert_eq!(command.arguments, "high + quiet");
            assert_eq!(command.channel_id, "C123");
            assert_eq!(command.sender_id, "U456");
            assert!(!format!("{command:?}").contains("quiet"));
            if seen.insert(command.replay_key.clone()) {
                SlackSocketDecision::AcceptWithPrivateReply("Reasoning high".into())
            } else {
                SlackSocketDecision::Ignore
            }
        };
        for _ in 0..2 {
            assert!(matches!(
                socket.next(&catalog, &policy, &mut decide).await.unwrap(),
                SlackSocketEvent::Command(_)
            ));
        }
        let SlackSocketEvent::Message(message) =
            socket.next(&catalog, &policy, &mut decide).await.unwrap()
        else {
            panic!("expected ordinary text message")
        };
        assert_eq!(message.text(), "normal message");
        assert_eq!(message.context(), ChatContext::Thread("1234.000001"));
        assert!(matches!(
            socket.next(&catalog, &policy, &mut decide).await,
            Err(Error::Transport)
        ));
        assert_eq!(appeals, 3); // one accepted, its duplicate, and one ACK-only
        socket_server.await.unwrap();
        server.abort();
    })
    .await
    .unwrap();
}

async fn connected_pair(slack: &Slack) -> (SlackSocketMode<'_>, WebSocketStream<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/link/", listener.local_addr().unwrap());
    let (socket, peer) = tokio::join!(slack.open_socket(&url), async {
        let mut peer = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        peer.send(Frame::Text(
            json!({"type":"hello","connection_info":{"app_id":"A123"}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        peer
    });
    (socket.unwrap(), peer)
}

fn ordinary_event(id: &str) -> Value {
    json!({"type":"events_api","envelope_id":id,"payload":{
        "type":"event_callback","team_id":"T123","api_app_id":"A123","event_id":"Ev123",
        "event":{"type":"message","channel":"C123","user":"U456","text":"save me",
            "ts":"1234.000020","thread_ts":"1234.000001"}}})
}

#[tokio::test]
async fn socket_persistence_failure_withholds_ack_and_retires_connection() {
    let slack = Slack::new(
        ["xoxb-", "fixture"].concat(),
        "fixture-secret",
        "T123",
        "A123",
    )
    .unwrap();
    let catalog = CommandCatalog::new(&[SPEC]).unwrap();
    let policy = AccessPolicy::new(&[RULE]);
    for event in [
        ordinary_event("message"),
        choice_event("button", "button", "1234.000030"),
        reaction_event("reaction", "U456", "reaction_added"),
        slash("cmd", "trigger-1", true),
    ] {
        let (mut socket, mut peer) = connected_pair(&slack).await;
        peer.send(Frame::Text(event.to_string().into()))
            .await
            .unwrap();
        let result = timeout(
            Duration::from_secs(2),
            socket.next_with_admission(&catalog, &policy, |_| {
                std::future::ready(Err(Error::GatewayBackpressure))
            }),
        )
        .await
        .unwrap();
        assert!(
            matches!(result, Err(Error::GatewayBackpressure)),
            "host could not persist {}",
            event["envelope_id"]
        );
        assert!(matches!(
            socket
                .next(&catalog, &policy, |_| SlackSocketDecision::Accept)
                .await,
            Err(Error::Transport)
        ));
        drop(socket);
        assert!(!matches!(
            timeout(Duration::from_secs(1), peer.next()).await.unwrap(),
            Some(Ok(Frame::Text(_)))
        ));
    }
}

#[tokio::test]
async fn socket_admission_precedes_ack_and_replay_does_not_return_work() {
    let slack = Slack::new(
        ["xoxb-", "fixture"].concat(),
        "fixture-secret",
        "T123",
        "A123",
    )
    .unwrap();
    let catalog = CommandCatalog::new(&[SPEC]).unwrap();
    let policy = AccessPolicy::new(&[RULE]);
    let (mut socket, mut peer) = connected_pair(&slack).await;
    let mut seen = HashSet::new();
    let started = tokio::sync::Notify::new();
    let release = tokio::sync::Notify::new();
    let mut admit = |event: &SlackSocketEvent<'_>| {
        let SlackSocketEvent::Message(message) = event else {
            panic!("wrong event")
        };
        assert_eq!(message.context(), ChatContext::Thread("1234.000001"));
        let first = seen.insert(message.event_id().to_owned());
        let gate = &release;
        started.notify_one();
        async move {
            if first {
                gate.notified().await;
                Ok(SlackSocketDecision::AcceptWithPrivateReply(
                    "not a command".into(),
                ))
            } else {
                Ok(SlackSocketDecision::Ignore)
            }
        }
    };
    timeout(Duration::from_secs(3), async {
        let receive = async {
            let event = socket
                .next_with_admission(&catalog, &policy, &mut admit)
                .await
                .unwrap();
            assert!(matches!(event, SlackSocketEvent::Message(_)));
            assert!(matches!(
                socket
                    .next_with_admission(&catalog, &policy, &mut admit)
                    .await,
                Err(Error::Transport)
            ));
        };
        let send = async {
            for id in ["first", "retry"] {
                peer.send(Frame::Text(ordinary_event(id).to_string().into()))
                    .await
                    .unwrap();
                if id == "first" {
                    started.notified().await;
                    assert!(
                        timeout(Duration::from_millis(20), peer.next())
                            .await
                            .is_err()
                    );
                    release.notify_one();
                }
                let ack = peer.next().await.unwrap().unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(ack.to_text().unwrap()).unwrap(),
                    json!({"envelope_id":id})
                );
            }
            peer.send(Frame::Text(json!({"type":"disconnect"}).to_string().into()))
                .await
                .unwrap();
        };
        tokio::join!(receive, send);
    })
    .await
    .unwrap();
    assert_eq!(seen.len(), 1);
}

#[tokio::test]
async fn socket_admission_cancellation_retires_unacknowledged_socket() {
    let slack = Slack::new(
        ["xoxb-", "fixture"].concat(),
        "fixture-secret",
        "T123",
        "A123",
    )
    .unwrap();
    let catalog = CommandCatalog::new(&[SPEC]).unwrap();
    let policy = AccessPolicy::new(&[RULE]);
    let (mut socket, mut peer) = connected_pair(&slack).await;
    peer.send(Frame::Text(ordinary_event("cancel").to_string().into()))
        .await
        .unwrap();
    let started = tokio::sync::Notify::new();
    tokio::select! {
        _ = socket.next_with_admission(&catalog, &policy, |_| {
            started.notify_one();
            std::future::pending()
        }) => panic!("admission should be pending"),
        result = timeout(Duration::from_secs(1), started.notified()) => result.unwrap(),
    }
    assert!(!socket.usable);
    drop(socket);
    assert!(!matches!(
        timeout(Duration::from_secs(1), peer.next()).await.unwrap(),
        Some(Ok(Frame::Text(_)))
    ));
}

#[tokio::test]
async fn hello_from_a_different_app_is_rejected() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "ws://{}/link/?ticket=fixture",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut wire = accept_async(tcp).await.unwrap();
        wire.send(Frame::Text(
            json!({"type":"hello","connection_info":{"app_id":"A999"}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    });
    let slack = Slack::new("xoxb-fixture-bot", "fixture-secret", "T123", "A123").unwrap();
    assert!(matches!(
        slack.open_socket(&url).await,
        Err(Error::Authentication)
    ));
    server.await.unwrap();
}

#[test]
fn discovery_accepts_only_slack_websocket_routes() {
    for url in [
        "wss://wss.slack.com/link/?ticket=fixture",
        "wss://wss-111.slack.com/link/?ticket=fixture",
    ] {
        assert!(is_slack_socket(&Url::parse(url).unwrap()));
    }
    for url in [
        "ws://wss.slack.com/link/?ticket=fixture",
        "wss://wss.slack.com.invalid/link/?ticket=fixture",
        "wss://wss.slack.com@host.invalid/link/?ticket=fixture",
        "wss://user@wss.slack.com/link/?ticket=fixture",
        "wss://wss.slack.com:444/link/?ticket=fixture",
        "wss://wss.slack.com/other",
        "wss://wss.slack.com/link/#frag",
    ] {
        assert!(!is_slack_socket(&Url::parse(url).unwrap()), "{url}");
    }
}

fn choice_event(id: &str, kind: &str, post: &str) -> Value {
    let action = if kind == "button" {
        json!({"type":"button","block_id":"menu-button","action_id":"menu-button:high",
            "action_ts":"1234.000040","value":"high"})
    } else {
        json!({"type":"static_select","block_id":"menu-list","action_id":"menu-list",
            "action_ts":"1234.000041","selected_option":{"value":"high"}})
    };
    json!({"type":"interactive","envelope_id":id,"accepts_response_payload":true,"payload":{
        "type":"block_actions","team":{"id":"T123"},"user":{"id":"U456"},"api_app_id":"A123",
        "channel":{"id":"C123"},"container":{"type":"message","channel_id":"C123","message_ts":post,
            "thread_ts":"1234.000001"},"message":{"ts":post,"thread_ts":"1234.000001"},
        "trigger_id":"discard-trigger-fixture","token":"discard-token-fixture",
        "response_url":"https://unavailable.invalid","actions":[action]
    }})
}

fn reaction_event(id: &str, actor: &str, event_kind: &str) -> Value {
    json!({"type":"events_api","envelope_id":id,"payload":{"type":"event_callback","team_id":"T123",
        "event_id":"EvReaction123","api_app_id":"A123","event":{"type":event_kind,"user":actor,
        "reaction":"white_check_mark","item":{"type":"message","channel":"C123","ts":"1234.000032"}}}})
}

#[tokio::test]
async fn socket_returns_scoped_buttons_lists_and_approval_candidates() {
    use crate::slack::{ApprovalDecision, MenuChoice, MenuStyle};
    use axum::Json;
    timeout(Duration::from_secs(8), async {
        let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socket_url = format!("ws://{}/link/?ticket=fixture",ws_listener.local_addr().unwrap());
        let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}",http_listener.local_addr().unwrap());
        let http_server = tokio::spawn(async move {
            axum::serve(http_listener,Router::new()
                .route("/api/chat.postMessage",post(|Json(body):Json<Value>| async move {
                    assert_eq!(body["channel"],"C123");
                    assert_eq!(body["thread_ts"],"1234.000001");
                    let ts = match body["blocks"][1]["block_id"].as_str() {
                        Some("menu-button") => "1234.000030",
                        Some("menu-list") => "1234.000031",
                        None => "1234.000032",
                        other => panic!("unexpected fixture: {other:?}")
                    };
                    Json(json!({"ok":true,"channel":"C123","ts":ts}))
                }))
                .route("/api/reactions.add",post(|Json(body):Json<Value>| async move {
                    assert_eq!(body["timestamp"],"1234.000032");
                    Json(json!({"ok":true}))
                }))).await.unwrap();
        });
        let ws_server = tokio::spawn(async move {
            let (tcp,_) = ws_listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            ws.send(Frame::Text(json!({"type":"hello","connection_info":{"app_id":"A123"}}).to_string().into())).await.unwrap();
            let msg = json!({"type":"events_api","envelope_id":"original","payload":{"type":"event_callback",
                "team_id":"T123","api_app_id":"A123","event_id":"EvOriginal","event":{"type":"message",
                "channel":"C123","user":"U456","text":"app command","ts":"1234.000020","thread_ts":"1234.000001"}}});
            let mut bad_choice = choice_event("wrong-context","button","1234.000030");
            bad_choice["payload"]["message"]["thread_ts"] = json!("1234.000002");
            let mut wrong_actor = choice_event("wrong-actor","button","1234.000030");
            wrong_actor["payload"]["user"]["id"] = json!("U999");
            let mut wrong_app = choice_event("wrong-app","button","1234.000030");
            wrong_app["payload"]["api_app_id"] = json!("A999");
            for body in [
                msg, wrong_app, bad_choice, wrong_actor,
                choice_event("buttons","button","1234.000030"),
                choice_event("button-replay","button","1234.000030"),
                choice_event("dropdown","static_select","1234.000031"),
                reaction_event("removal","U456","reaction_removed"),
                reaction_event("other-reactor","U999","reaction_added"),
                reaction_event("approved","U456","reaction_added"),
            ] {
                ws.send(Frame::Text(body.to_string().into())).await.unwrap();
                let ack:Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
                assert_eq!(ack,json!({"envelope_id":body["envelope_id"]}));
            }
        });

        let mut slack = Slack::new("xoxb-fixture-bot","fixture-secret","T123","A123").unwrap();
        slack.origin=origin;
        let mut socket=slack.open_socket(&socket_url).await.unwrap();
        let commands=[SPEC];
        let catalog=CommandCatalog::new(&commands).unwrap();
        let rules=[
            AccessRule { context:ContextScope::Thread("1234.000001"), ..RULE },
            AccessRule { context:ContextScope::Thread("1234.000001"), interaction:Interaction::Approval,..RULE },
        ];
        let policy=AccessPolicy::new(&rules);
        let SlackSocketEvent::Message(origin)=socket.next(&catalog,&policy, |_| panic!("not slash")).await.unwrap() else {panic!("expected original message")};
        let options=[MenuChoice{id:"high",label:"High"}];
        let button=slack.post_menu(&origin,"Pick","menu-button",MenuStyle::Buttons,&options, &policy).await.unwrap();
        let list=slack.post_menu(&origin,"Pick","menu-list",MenuStyle::Dropdown,&options, &policy).await.unwrap();
        let prompt=slack.post_approval_reactions(&origin,"Approve?",&policy).await.unwrap();
        assert!(prompt.failed_seeds().is_empty());
        let mut seen=HashSet::new();
        for n in 0..5 {
            let SlackSocketEvent::Choice(candidate)=socket.next(&catalog,&policy, |_| panic!("not slash")).await.unwrap() else {panic!("expected choice candidate")};
            assert_eq!(candidate.channel_id(),"C123");
            let menu=if n==4 {&list} else {&button};
            assert_eq!(candidate.message_timestamp(),menu.message_id());
            assert!(candidate.authorize(&slack,menu,&AccessPolicy::new(&rules[1..])).is_err());
            if n<2 { assert!(candidate.authorize(&slack,menu,&policy).is_err()); }
            else {
                assert_eq!(candidate.authorize(&slack,menu,&policy).unwrap(),"high");
                assert_eq!(seen.insert(candidate.replay_key().to_owned()),n!=3);
                let wrong_menu=if n==4 {&button} else {&list};
                assert!(candidate.authorize(&slack,wrong_menu,&policy).is_err());
            }
        }
        let SlackSocketEvent::ApprovalReaction(other)=socket.next(&catalog,&policy, |_| panic!("not slash")).await.unwrap() else {panic!("expected reaction")};
        assert!(other.authorize(&slack,&prompt,&policy).unwrap().is_none());
        let SlackSocketEvent::ApprovalReaction(candidate)=socket.next(&catalog,&policy, |_| panic!("not slash")).await.unwrap() else {panic!("expected reaction")};
        assert_eq!(candidate.channel_id(),"C123");
        assert_eq!(candidate.message_timestamp(),prompt.message_timestamp());
        assert!(candidate.authorize(&slack,&prompt,&AccessPolicy::new(&rules[..1])).unwrap().is_none());
        let admitted=candidate.authorize(&slack,&prompt,&policy).unwrap().unwrap();
        assert_eq!(admitted.event_id(),"EvReaction123");
        assert_eq!(admitted.authorized_decision(&policy),Some(ApprovalDecision::Approve));
        ws_server.await.unwrap();
        http_server.abort();
    }).await.unwrap();
}
