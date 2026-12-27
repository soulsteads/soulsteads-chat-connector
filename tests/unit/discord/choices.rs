use super::super::{GatewayEvent, Scope, message};
use super::*;
use crate::Provider;
use crate::test_support::server;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, tungstenite::Message as Frame};

fn incoming() -> Value {
    json!({"id":"400","type":0,"channel_id":"300","content":"ping","guild_id":"900",
        "author":{"id":"200","bot":false}})
}

#[tokio::test]
async fn discord_menu_components_roundtrip_in_exact_thread_and_main() {
    use crate::access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope};
    let (api, calls) = server(vec![
        (
            200,
            "",
            json!({"id":"300","guild_id":"900","type":11,"parent_id":"301"}).to_string(),
        ),
        (201, "", json!({"id":"500","channel_id":"300"}).to_string()),
        (204, "", String::new()),
        (
            200,
            "",
            json!({"id":"300","guild_id":"900","type":0}).to_string(),
        ),
        (201, "", json!({"id":"501","channel_id":"300"}).to_string()),
        (204, "", String::new()),
    ]);
    let mut bot = Discord::new("fixture.token", "100").unwrap();
    bot.api = api;
    let offered = [
        DiscordChoice {
            id: "fast",
            label: "Fast",
        },
        DiscordChoice {
            id: "no",
            label: "No",
        },
    ];
    for (thread, style, intent, post) in [
        (
            true,
            DiscordChoiceStyle::Buttons,
            ChoiceIntent::Approval,
            "500",
        ),
        (
            false,
            DiscordChoiceStyle::Select,
            ChoiceIntent::Command,
            "501",
        ),
    ] {
        let mut source = message(&incoming(), "100", Scope::DirectAndGuildMessages).unwrap();
        bot.resolve_context(&mut source).await.unwrap();
        assert!(
            calls
                .recv()
                .unwrap()
                .request
                .starts_with("GET /channels/300 ")
        );
        let context = if thread {
            ContextScope::Thread("300")
        } else {
            ContextScope::Main
        };
        let make = |interaction| {
            [AccessRule {
                provider: Provider::Discord,
                conversation: "300",
                context,
                sender: SenderScope::Exact("200"),
                interaction,
            }]
        };
        let rules = make(if thread {
            Interaction::Approval
        } else {
            Interaction::Command
        });
        let wrong_rules = make(if thread {
            Interaction::Command
        } else {
            Interaction::Approval
        });
        let policy = AccessPolicy::new(&rules);
        let wrong = AccessPolicy::new(&wrong_rules);
        let spec = || DiscordMenuSpec {
            id: "opaque",
            intent,
            style,
            choices: &offered,
        };
        assert!(matches!(
            bot.post_choice_menu(&source, "Choose one", spec(), &wrong)
                .await,
            Err(Error::Authentication)
        ));
        assert!(calls.try_recv().is_err());
        let pending = bot
            .post_choice_menu(&source, "Choose one", spec(), &policy)
            .await
            .unwrap();
        assert_eq!(pending.message_id(), post);
        assert_eq!(pending.original_message().context(), source.context());
        let call = calls.recv().unwrap();
        assert!(call.request.starts_with("POST /channels/300/messages "));
        assert_eq!(
            call.body["message_reference"],
            json!({"message_id":"400","channel_id":"300","fail_if_not_exists":true})
        );
        assert_eq!(
            call.body["allowed_mentions"],
            json!({"parse":[],"replied_user":false})
        );
        let data = if thread {
            assert_eq!(
                call.body["components"][0]["components"][0]["custom_id"],
                "opaque:fast"
            );
            json!({"component_type":2,"custom_id":"opaque:fast"})
        } else {
            assert_eq!(
                call.body["components"][0]["components"][0]["options"][0]["value"],
                "fast"
            );
            json!({"component_type":3,"custom_id":"opaque","values":["fast"]})
        };
        let payload = json!({"type":3,"id":"814","token":"synthetic-token","guild_id":"900",
            "channel_id":"300","application_id":"100","member":{"user":{"id":"200"}},
            "message":{"id":post,"channel_id":"300","author":{"id":"100"}},"data":data});
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let good = payload.clone();
        let peer = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(tcp).await.unwrap();
            let hello = json!({"op":10,"d":{"heartbeat_interval":60000}});
            socket
                .send(Frame::Text(hello.to_string().into()))
                .await
                .unwrap();
            socket.next().await.unwrap().unwrap();
            let ready = json!({"op":0,"s":1,"t":"READY","d":{"user":{"id":"100"}}});
            socket
                .send(Frame::Text(ready.to_string().into()))
                .await
                .unwrap();
            let frame = json!({"op":0,"s":2,"t":"INTERACTION_CREATE","d":good});
            socket
                .send(Frame::Text(frame.to_string().into()))
                .await
                .unwrap();
            socket.close(None).await.unwrap();
        });
        let mut gateway = bot
            .connect_with_commands_to(&url, Scope::DirectMessages, Some("900"))
            .await
            .unwrap();
        let GatewayEvent::ComponentInteraction(selection) = gateway.next_event().await.unwrap()
        else {
            panic!("expected component");
        };
        assert_eq!(selection.event_id(), "814");
        assert_eq!(pending.authorized_choice(&selection, &policy), Some("fast"));
        assert_eq!(pending.authorized_choice(&selection, &wrong), None);
        for (path, value) in [
            ("/member/user/id", "201"),
            ("/guild_id", "901"),
            ("/channel_id", "305"),
            ("/message/id", "505"),
            ("/application_id", "101"),
            ("/message/author/id", "101"),
            ("/data/custom_id", "unrelated"),
        ] {
            let mut p = payload.clone();
            *p.pointer_mut(path).unwrap() = json!(value);
            if let Some(altered) = parse(&p, "100", "900", &bot.connection_identity) {
                assert_eq!(pending.authorized_choice(&altered, &policy), None, "{path}");
            }
        }
        let mut p = payload.clone();
        if thread {
            p["data"]["custom_id"] = json!("opaque:unknown");
        } else {
            p["data"]["values"] = json!(["unknown"]);
        }
        let altered = parse(&p, "100", "900", &bot.connection_identity).unwrap();
        assert_eq!(pending.authorized_choice(&altered, &policy), None);
        bot.acknowledge_choice(&pending, selection, "Choice received", &policy)
            .await
            .unwrap();
        let ack = calls.recv().unwrap();
        assert!(
            ack.request
                .starts_with("POST /interactions/814/synthetic-token/callback ")
        );
        assert_eq!(ack.body["type"], 4);
        assert_eq!(ack.body["data"]["flags"], 64);
        assert_eq!(ack.body["data"]["allowed_mentions"]["parse"], json!([]));
        peer.await.unwrap();
    }
    assert!(calls.try_recv().is_err());
}
