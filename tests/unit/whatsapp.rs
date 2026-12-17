use super::*;
use crate::test_support::server;

fn bot(account: &str, phone: &str) -> WhatsApp {
    WhatsApp::new("access-fixture", "app-secret", "verify-me", account, phone).unwrap()
}

fn sign(body: &[u8]) -> String {
    let mut hmac = verifier("app-secret");
    hmac.update(body);
    format!("sha256={:x}", hmac.finalize().into_bytes())
}

fn event(id: &str, from: &str) -> Value {
    json!({"from":from,"id":id,"type":"text","text":{"body":"ping"}})
}

fn entry(account: &str, phone: &str, messages: Vec<Value>) -> Value {
    json!({"id":account,"changes":[{
        "field":"messages",
        "value":{"messaging_product":"whatsapp","metadata":{"phone_number_id":phone},"messages":messages}
    }]})
}

#[test]
fn validates_challenge_and_authenticates_exact_raw_bytes() {
    let bot = bot("1234", "5678");
    assert_eq!(bot.challenge("subscribe", "verify-me", "001"), Ok("001"));
    assert_eq!(
        bot.challenge("subscribe", "verify-mE", "001"),
        Err(Error::Authentication)
    );
    assert_eq!(
        bot.challenge("publish", "verify-me", "001"),
        Err(Error::Authentication)
    );
    assert_eq!(
        bot.challenge("subscribe", "verify-me", ""),
        Err(Error::Payload)
    );
    // OpenSSL fixture for key "app-secret" and bytes "{}".
    let body = br#"{}"#;
    let signature = "sha256=bd9549eb87a414d3df28b5a60ea86d4a11e2f1c6258edbd18f56d3c23c0f908d";
    assert!(bot.events(signature, body).unwrap().is_empty());
    assert!(matches!(
        bot.events(signature, br#"{ }"#),
        Err(Error::Authentication)
    ));
    assert!(matches!(
        bot.events("sha256=z", body),
        Err(Error::Authentication)
    ));
    assert!(matches!(
        bot.events(signature, &vec![b' '; MAX_BODY + 1]),
        Err(Error::Payload)
    ));
}

#[tokio::test]
async fn processes_bound_batches_and_replies_with_exact_contact_and_context() {
    use crate::{access::ContextScope, commands::connector_fixture::*};
    let (url, requests) = server(vec![(
        200,
        "",
        json!({"messages":[{"id":"wamid.sent"}]}).to_string(),
    )]);
    let mut connector = bot("1234", "5678");
    connector.origin = url;
    let mut command = event("wamid.second", "15125550101");
    command["text"]["body"] = json!(TEXT);
    let payload = json!({
        "object":"whatsapp_business_account",
        "entry":[
            entry("other", "5678", vec![event("wamid.other", "1212")]),
            entry("1234", "9999", vec![event("wamid.phone", "1212")]),
            entry("1234", "5678", vec![
                event("wamid.first", "15125550100"),
                event("wamid.first", "15125550100"),
                command,
                event("wamid.path", "../123"),
                json!({"id":"wamid.group","from":"15125550100","type":"text",
                    "text":{"body":"ping"},"group_id":"group-example"}),
                json!({"id":"wamid.image","from":"15125550100","type":"image"}),
                json!({"id":"wamid.status","status":"delivered"}),
            ])
        ]
    });
    let body = serde_json::to_vec(&payload).unwrap();
    let events = connector.events(&sign(&body), &body).unwrap();
    assert_eq!(
        events.iter().map(Message::event_id).collect::<Vec<_>>(),
        ["wamid.first", "wamid.second"]
    );
    assert_eq!(events[0].provider(), Provider::WhatsApp);
    assert_eq!(events[1].sender_id(), "15125550101");
    assert_eq!(events[1].conversation_id(), "15125550101");
    assert_eq!(events[1].thread_id(), None);
    assert_command(
        &events[1],
        Provider::WhatsApp,
        "15125550101",
        ContextScope::Main,
        "15125550101",
    );
    assert_eq!(
        bot("9999", "5678").reply(&events[1], "pong").await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        bot("1234", "9999").reply(&events[1], "pong").await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        connector.reply(&events[1], &"q".repeat(4097)).await,
        Err(Error::TextLimit)
    );
    assert_eq!(
        connector
            .reply(&events[1], "pong")
            .await
            .unwrap()
            .message_id,
        "wamid.sent"
    );
    let request = requests.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(request.request, "POST /5678/messages HTTP/1.1\r\n");
    assert!(
        request
            .headers
            .iter()
            .any(|line| line.eq_ignore_ascii_case("Authorization: Bearer access-fixture"))
    );
    assert_eq!(
        request.body,
        json!({
            "messaging_product":"whatsapp","recipient_type":"individual","to":"15125550101",
            "context":{"message_id":"wamid.second"},"type":"text",
            "text":{"body":"pong","preview_url":false}
        })
    );
}

#[tokio::test]
async fn username_only_bsuid_replies_use_recipient_without_phone_fallback() {
    let (url, calls) = server(vec![(
        200,
        "",
        json!({"messages":[{"id":"wamid.sent"}]}).to_string(),
    )]);
    let mut connector = bot("1234", "5678");
    connector.origin = url;
    let payload = json!({
        "object":"whatsapp_business_account",
        "entry":[entry("1234","5678",vec![
            json!({"from_user_id":"US.Ab123","id":"wamid.username","type":"text","text":{"body":"ping"}}),
            json!({"from_user_id":"US.Ab123","from":"15125550100","id":"wamid.both","type":"text","text":{"body":"ping"}}),
            json!({"from_user_id":"US.bad/path","id":"wamid.ignored","type":"text","text":{"body":"ping"}}),
        ])]
    });
    let body = serde_json::to_vec(&payload).unwrap();
    let events = connector.events(&sign(&body), &body).unwrap();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|event| event.sender_id() == "US.Ab123"));
    connector.reply(&events[0], "pong").await.unwrap();
    let call = calls.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(call.body["recipient"], "US.Ab123");
    assert!(call.body.get("to").is_none());
    assert_eq!(call.body["context"]["message_id"], "wamid.username");
}

#[tokio::test]
async fn graph_rejection_does_not_fall_back_to_an_unquoted_message() {
    let (url, requests) = server(vec![(
        400,
        "",
        r#"{"error":{"message":"rejected"}}"#.into(),
    )]);
    let mut connector = bot("1234", "5678");
    connector.origin = url;
    let body = serde_json::to_vec(&json!({
        "object":"whatsapp_business_account",
        "entry":[entry("1234","5678",vec![event("wamid.original", "15125550100")])]
    }))
    .unwrap();
    let events = connector.events(&sign(&body), &body).unwrap();
    assert_eq!(
        connector.reply(&events[0], "pong").await,
        Err(Error::Rejected(400))
    );
    let call = requests.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(call.body["context"]["message_id"], "wamid.original");
    assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn generic_typing_does_not_mark_read_but_named_opt_in_uses_exact_stanza() {
    use crate::{Typing, TypingOutcome};
    let (url, calls) = server(vec![(200, "", json!({"success":true}).to_string())]);
    let mut connector = bot("1234", "5678");
    connector.origin = url.clone();
    let mut other = bot("1234", "9999");
    other.origin = url;
    let payload = json!({"object":"whatsapp_business_account","entry":[
        entry("1234","5678",vec![event("wamid.first","15125550100")])
    ]});
    let body = serde_json::to_vec(&payload).unwrap();
    let events = connector.events(&sign(&body), &body).unwrap();
    assert_eq!(other.typing(&events[0]).await, Err(Error::WrongDestination));
    assert_eq!(
        other.typing_and_mark_read(&events[0]).await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        connector.typing(&events[0]).await,
        Ok(TypingOutcome::Unsupported)
    );
    assert!(calls.try_recv().is_err());
    assert_eq!(
        connector.typing_and_mark_read(&events[0]).await,
        Ok(TypingOutcome::Sent)
    );
    let call = calls.recv().unwrap();
    assert!(call.request.starts_with("POST /5678/messages "));
    assert!(
        call.headers
            .iter()
            .any(|h| h.eq_ignore_ascii_case("Authorization: Bearer access-fixture"))
    );
    assert_eq!(
        call.body,
        json!({"messaging_product":"whatsapp","status":"read",
        "message_id":"wamid.first","typing_indicator":{"type":"text"}})
    );
    assert!(calls.try_recv().is_err());
}
