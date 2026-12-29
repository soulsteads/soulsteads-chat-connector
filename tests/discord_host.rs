#![cfg(feature = "discord")]

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use soulsteads_chat_connector::discord::{
    HostGateway, HostGatewayEvent, HostGatewayIdentify, HostGatewayPhase, HostGatewaySession,
    HostInteractionTransport,
};
use tokio_tungstenite::accept_async;

#[test]
fn host_ready_exposes_both_identity_facts_only_for_ready_dispatch() {
    let mut packet = json!({"op":0,"t":"READY","d":{
        "user":{"id":"70002"},"application":{"id":"70001"}
    }});
    let proof = HostGateway::decode_ready(&packet).unwrap();
    assert_eq!(proof.bot_id, "70002");
    assert_eq!(proof.application_id, "70001");
    packet["op"] = json!(1);
    assert!(HostGateway::decode_ready(&packet).is_none());
}

#[test]
fn host_message_keeps_physical_channel_and_caption_provenance() {
    let mut packet = json!({"t":"MESSAGE_CREATE","d":{
        "id":81000,"channel_id":"71002","guild_id":"72001",
        "message_reference":{"channel_id":"71001"},
        "author":{"id":"74001"},"content":"  <@!70002> /model two  ",
        "attachments":[{"id":"80001"}]
    }});
    let message = HostGateway::decode_message(&packet).unwrap();
    assert_eq!(message.channel_id, "71002");
    assert_eq!(message.message_id, "81000");
    assert_eq!(message.guild_id.as_deref(), Some("72001"));
    assert_eq!(message.text_for_bot("70002"), ("/model two", true));
    assert!(message.has_attachments);
    for attachments in [json!(null), json!([]), json!({"unexpected":true})] {
        packet["d"]["attachments"] = attachments;
        assert_eq!(
            HostGateway::decode_message(&packet)
                .unwrap()
                .has_attachments,
            packet["d"]["attachments"].is_object()
        );
    }
}

fn interaction() -> Value {
    json!({"op":0,"t":"INTERACTION_CREATE","d":{
        "id":"4194304001","type":2,"application_id":"70001","guild_id":"72001",
        "token":"synthetic-token","channel_id":"71002","channel":{"id":"71002","parent_id":"71001"},
        "member":{"user":{"id":"74001","bot":false}},
        "data":{"type":1,"id":"73001","name":"messaging_help","guild_id":"72001","options":[]}
    }})
}

#[test]
fn host_interaction_does_not_substitute_occurrence_for_registration_guild() {
    let mut packet = interaction();
    for registration in [Some("72001"), None, Some("72002")] {
        packet["d"]["data"]["guild_id"] = json!(registration);
        let dispatch = HostInteractionTransport::decode_dispatch(&packet).unwrap();
        assert_eq!(
            dispatch.matches_registration("70001", "72001", "73001"),
            registration == Some("72001")
        );
        assert!(!dispatch.matches_registration("70001", "72001", "73002"));
        assert!(!dispatch.matches_registration("70002", "72001", "73001"));
        assert_eq!(dispatch.guild_id, "72001");
        assert_eq!(dispatch.channel_id, "71002");
        assert_eq!(dispatch.id, 4_194_304_001);
        assert_eq!(dispatch.published_at_ms, 1_420_070_401_000);
        assert_eq!(
            dispatch.command().unwrap().registration_guild.as_deref(),
            registration
        );
    }
    packet["d"]["channel"]["id"] = json!("71001");
    assert!(HostInteractionTransport::decode_dispatch(&packet).is_none());
    packet["d"]["channel_id"] = json!(null);
    assert_eq!(
        HostInteractionTransport::decode_dispatch(&packet)
            .unwrap()
            .channel_id,
        "71001"
    );
}

#[test]
fn host_decoder_refuses_options_on_argument_free_commands() {
    let mut packet = interaction();
    packet["d"]["data"]["options"] = json!([{"type":3,"name":"query","value":"fixture"}]);
    assert!(HostInteractionTransport::decode_dispatch(&packet).is_none());
}

#[test]
fn host_button_decoder_keeps_original_scope_and_receipt() {
    let mut packet = interaction();
    packet["d"]["type"] = json!(3);
    packet["d"]["data"] = json!({"component_type":2,"custom_id":"fixture:approve"});
    packet["d"]["message"] = json!({"id":"80001","channel_id":"71003","flags":68});
    let dispatch = HostInteractionTransport::decode_dispatch(&packet).unwrap();
    let button = dispatch.button().unwrap();
    assert_eq!(button.custom_id, "fixture:approve");
    assert_eq!(button.message_id, "80001");
    assert_eq!(button.message_channel_id, "71003");
    assert_eq!(dispatch.channel_id, "71002");
    assert_eq!(dispatch.user_id, "74001");
    assert!(button.message_is_private);
    assert!(dispatch.string_select().is_none());
    packet["d"]["data"]["values"] = json!(["unexpected"]);
    assert!(HostInteractionTransport::decode_dispatch(&packet).is_none());
    packet["d"]["data"] = json!({"component_type":2,"custom_id":"fixture\ncontrol"});
    assert!(HostInteractionTransport::decode_dispatch(&packet).is_none());
}

#[test]
fn host_string_select_keeps_message_scope_distinct_from_invocation_channel() {
    let mut packet = interaction();
    packet["d"]["type"] = json!(3);
    packet["d"]["data"] =
        json!({"component_type":3,"custom_id":"synthetic:model","values":["handle"]});
    packet["d"]["message"] = json!({"id":"18446744073709551615","channel_id":"71003","flags":68});
    let dispatch = HostInteractionTransport::decode_dispatch(&packet).unwrap();
    assert_eq!(dispatch.user_id, "74001");
    assert!(!dispatch.user_is_bot);
    let select = dispatch.string_select().unwrap();
    assert_eq!(select.message_id, "18446744073709551615");
    assert_eq!(select.message_channel_id, "71003");
    assert_ne!(select.message_channel_id, dispatch.channel_id);
    assert!(select.message_is_private);
    packet["d"]["message"]["flags"] = json!(4);
    assert!(
        !HostInteractionTransport::decode_dispatch(&packet)
            .unwrap()
            .string_select()
            .unwrap()
            .message_is_private
    );
    packet["d"]["data"]["values"] = json!(["handle", "extra"]);
    assert!(HostInteractionTransport::decode_dispatch(&packet).is_none());
}

#[tokio::test]
async fn host_private_picker_and_defer_wire_are_one_shot() {
    use axum::{
        Json, Router, extract::Request, http::StatusCode, response::IntoResponse, routing::post,
    };
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::time::Instant;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let record = calls.clone();
    let router = Router::new().fallback(post(move |request: Request| {
        let record = record.clone();
        async move {
            let uri = request.uri().clone();
            assert!(!request.headers().contains_key("authorization"));
            let bytes = axum::body::to_bytes(request.into_body(), 64 * 1024)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            record.lock().unwrap().push((uri.clone(), body));
            if uri.path().contains("/picker/") {
                Json(json!({"resource":{"type":4,"message":{
                    "id":"18446744073709551615","channel_id":"71002","flags":64
                }}}))
                .into_response()
            } else if uri.path().contains("/confirmed/") {
                StatusCode::NO_CONTENT.into_response()
            } else {
                StatusCode::OK.into_response()
            }
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let transport = HostInteractionTransport::new().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let picker = transport.callback(&base, 1, "picker", deadline).unwrap();
    assert!(
        picker
            .private_picker("choose", "synthetic:model", [("bad\nlabel", "h")])
            .await
            .is_none()
    );
    assert!(!picker.attempted());
    let receipt = picker
        .private_picker("choose", "synthetic:model", [("One", "h")])
        .await
        .unwrap();
    assert_eq!(
        receipt.private_message_id("71002").await.as_deref(),
        Some("18446744073709551615")
    );
    assert!(!picker.private_text("do not send again").await);
    let confirmed = transport.callback(&base, 2, "confirmed", deadline).unwrap();
    assert!(confirmed.defer_update().await);
    assert!(!confirmed.defer_update().await);
    let not_confirmed = transport
        .callback(&base, 3, "unconfirmed", deadline)
        .unwrap();
    assert!(!not_confirmed.defer_update().await);
    assert!(not_confirmed.attempted());
    assert!(!not_confirmed.defer_update().await);
    let buttons = transport.callback(&base, 4, "picker", deadline).unwrap();
    assert!(
        buttons
            .private_buttons("review", [("Allow", "a"), ("Deny", "a")])
            .await
            .is_none()
    );
    assert!(!buttons.attempted());
    let receipt = buttons
        .private_buttons("review", [("Allow", "a"), ("Deny", "d")])
        .await
        .unwrap();
    assert_eq!(
        receipt.private_message_id("71002").await.as_deref(),
        Some("18446744073709551615")
    );
    assert!(!buttons.private_text("no duplicate").await);
    let deferred = transport.callback(&base, 5, "confirmed", deadline).unwrap();
    assert!(deferred.defer_private_reply().await);
    assert!(!deferred.defer_private_reply().await);
    let unconfirmed = transport
        .callback(&base, 6, "unconfirmed", deadline)
        .unwrap();
    assert!(!unconfirmed.defer_private_reply().await);
    assert!(!unconfirmed.defer_private_reply().await);
    server.abort();

    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls[0].0.query(), Some("with_response=true"));
    assert_eq!(
        calls[0].1,
        json!({"type":4,"data":{
            "content":"choose","flags":64,"allowed_mentions":{"parse":[]},
            "components":[{"type":1,"components":[{"type":3,"custom_id":"synthetic:model",
                "min_values":1,"max_values":1,"options":[{"label":"One","value":"h"}]
            }]}]
        }})
    );
    for (uri, body) in &calls[1..3] {
        assert_eq!(uri.query(), None);
        assert_eq!(*body, json!({"type":6}));
    }
    assert_eq!(calls[4].0.query(), None);
    assert_eq!(calls[4].1, json!({"type":5,"data":{"flags":64}}));
    assert_eq!(calls[5].0.query(), None);
    assert_eq!(calls[5].1, calls[4].1);
    assert_eq!(calls[3].0.query(), Some("with_response=true"));
    assert_eq!(
        calls[3].1,
        json!({"type":4,"data":{
            "content":"review","flags":64,"allowed_mentions":{"parse":[]},
            "components":[{"type":1,"components":[
                {"type":2,"style":2,"label":"Allow","custom_id":"a"},
                {"type":2,"style":2,"label":"Deny","custom_id":"d"}
            ]}]
        }})
    );
}

#[tokio::test]
async fn host_gateway_uses_selected_identity_and_retains_resume_checkpoint() {
    use tokio_tungstenite::tungstenite::{
        Message,
        protocol::{CloseFrame, frame::coding::CloseCode},
    };
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", tcp.local_addr().unwrap());
    let fixture = tokio::spawn(async move {
        let (stream, _) = tcp.accept().await.unwrap();
        let mut wire = accept_async(stream).await.unwrap();
        wire.send(
            json!({"op":10,"d":{"heartbeat_interval":30_000}})
                .to_string()
                .into(),
        )
        .await
        .unwrap();
        let identify: Value =
            serde_json::from_str(wire.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(
            identify,
            json!({"op":2,"d":{"token":"fixture-discord-token","intents":4096,
                "properties":{"os":"fixture-os","browser":"fixture-host","device":"fixture-device"}}})
        );
        wire.send(
            json!({"op":0,"t":"READY","s":9,"d":{"session_id":"fixture-session"}})
                .to_string()
                .into(),
        )
        .await
        .unwrap();
        wire.send(json!({"op":7}).to_string().into()).await.unwrap();

        let (stream, _) = tcp.accept().await.unwrap();
        let mut wire = accept_async(stream).await.unwrap();
        wire.send(
            json!({"op":10,"d":{"heartbeat_interval":30_000}})
                .to_string()
                .into(),
        )
        .await
        .unwrap();
        let resume: Value =
            serde_json::from_str(wire.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(
            resume,
            json!({"op":6,"d":{"token":"fixture-discord-token","session_id":"fixture-session","seq":9}})
        );
        wire.send(
            json!({"op":0,"t":"RESUMED","s":10,"d":{}})
                .to_string()
                .into(),
        )
        .await
        .unwrap();
        wire.send(Message::Close(Some(CloseFrame {
            code: CloseCode::Library(4007),
            reason: "not displayed".into(),
        })))
        .await
        .unwrap();
    });
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let mut phase = HostGatewayPhase::Discovery;
        let mut checkpoint = HostGatewaySession::default();
        let identify = HostGatewayIdentify {
            intents: 4096,
            os: "fixture-os",
            browser: "fixture-host",
            device: "fixture-device",
        };
        let mut wire = HostGateway::connect(&url, "fixture-discord-token", identify, &mut phase)
            .await
            .unwrap();
        assert!(matches!(
            wire.next_event(&mut checkpoint, &mut phase).await.unwrap(),
            HostGatewayEvent::Hello { resuming: false }
        ));
        assert!(matches!(
            wire.next_event(&mut checkpoint, &mut phase).await.unwrap(),
            HostGatewayEvent::Ready {
                identified: true,
                ..
            }
        ));
        assert_eq!(checkpoint.session_id(), "fixture-session");
        assert!(matches!(
            wire.next_event(&mut checkpoint, &mut phase).await.unwrap(),
            HostGatewayEvent::Closed
        ));
        drop(wire);
        let mut wire = HostGateway::connect(&url, "fixture-discord-token", identify, &mut phase)
            .await
            .unwrap();
        assert!(matches!(
            wire.next_event(&mut checkpoint, &mut phase).await.unwrap(),
            HostGatewayEvent::Hello { resuming: true }
        ));
        assert!(matches!(
            wire.next_event(&mut checkpoint, &mut phase).await.unwrap(),
            HostGatewayEvent::Resumed
        ));
        assert!(matches!(
            wire.next_event(&mut checkpoint, &mut phase).await.unwrap(),
            HostGatewayEvent::Invalidated
        ));
        assert!(checkpoint.session_id().is_empty());
        fixture.await.unwrap();
    })
    .await
    .unwrap();
}
