use super::*;
use crate::{
    ChatContext, Provider,
    access::{AccessRule, ContextScope, Interaction, SenderScope},
    commands::CommandSpec,
};
use axum::{Router, http::HeaderMap, routing::post};
use std::collections::HashSet;
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;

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
