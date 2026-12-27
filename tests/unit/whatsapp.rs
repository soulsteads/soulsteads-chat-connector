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
        crate::Chat::respond_quoted(&connector, &events[0], "pong").await,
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

#[tokio::test]
async fn native_buttons_wait_for_a_known_selection_from_the_exact_actor_and_prompt() {
    let (url, requests) = server(vec![(
        200,
        "",
        json!({"messages":[{"id":"wamid.menu"}]}).to_string(),
    )]);
    let mut connector = bot("1234", "5678");
    connector.origin = url;
    let make_body = |entries: Vec<Value>| {
        json!({"object":"whatsapp_business_account","entry":entries}).to_string()
    };
    let body = make_body(vec![entry(
        "1234",
        "5678",
        vec![event("wamid.first", "15125550100")],
    )]);
    let incoming = connector
        .events(&sign(body.as_bytes()), body.as_bytes())
        .unwrap();
    use crate::access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope};
    let command_rule = AccessRule {
        provider: crate::Provider::WhatsApp,
        conversation: incoming[0].conversation_id(),
        context: ContextScope::Main,
        sender: SenderScope::Exact(incoming[0].sender_id()),
        interaction: Interaction::Command,
    };
    let grants = [command_rule];
    let policy = AccessPolicy::new(&grants);
    let text_grants = [AccessRule {
        interaction: Interaction::Text,
        ..command_rule
    }];
    let text_only = AccessPolicy::new(&text_grants);
    let revoked = AccessPolicy::new(&[]);
    let buttons = [
        WhatsAppQuickReplyButton {
            id: "select_fast",
            title: "Fast",
        },
        WhatsAppQuickReplyButton {
            id: "select_thorough",
            title: "Thorough",
        },
    ];
    for denied in [&text_only, &revoked] {
        assert!(matches!(
            connector
                .reply_with_quick_buttons(&incoming[0], "Choose", &buttons, denied)
                .await,
            Err(Error::Authentication)
        ));
    }
    assert!(requests.try_recv().is_err());
    for invalid in [vec![], vec![buttons[0]; 2], vec![buttons[0]; 4]] {
        assert!(matches!(
            connector
                .reply_with_quick_buttons(&incoming[0], "Choose", &invalid, &policy)
                .await,
            Err(Error::Configuration)
        ));
    }
    assert!(requests.try_recv().is_err());
    let menu = connector
        .reply_with_quick_buttons(&incoming[0], "Choose", &buttons, &policy)
        .await
        .unwrap();
    assert_eq!(menu.message_id(), "wamid.menu");
    let req = requests.recv().unwrap();
    assert!(req.request.starts_with("POST /5678/messages "));
    assert_eq!(
        req.body,
        json!({
            "messaging_product":"whatsapp", "recipient_type":"individual",
            "to":"15125550100", "context":{"message_id":"wamid.first"}, "type":"interactive",
            "interactive":{"type":"button","body":{"text":"Choose"},"action":{"buttons":[
                {"type":"reply","reply":{"id":"select_fast","title":"Fast"}},
                {"type":"reply","reply":{"id":"select_thorough","title":"Thorough"}}
            ]}}
        })
    );
    let choice = |id, actor, prompt, button| {
        json!({"id":id,"type":"interactive","from":actor,"context":{"id":prompt},
            "interactive":{"type":"button_reply","button_reply":{"id":button,"title":"Ignored"}}})
    };
    let accepted = choice("wamid.clicked", "15125550100", "wamid.menu", "select_fast");
    let payload = make_body(vec![
        entry(
            "9999",
            "5678",
            vec![choice(
                "wamid.wrong_account",
                "15125550100",
                "wamid.menu",
                "select_fast",
            )],
        ),
        entry(
            "1234",
            "9999",
            vec![choice(
                "wamid.wrong_phone",
                "15125550100",
                "wamid.menu",
                "select_fast",
            )],
        ),
        entry(
            "1234",
            "5678",
            vec![
                choice(
                    "wamid.wrong_actor",
                    "15125550101",
                    "wamid.menu",
                    "select_fast",
                ),
                choice(
                    "wamid.wrong_prompt",
                    "15125550100",
                    "wamid.other",
                    "select_fast",
                ),
                choice(
                    "wamid.unknown_button",
                    "15125550100",
                    "wamid.menu",
                    "run_something",
                ),
                accepted.clone(),
                accepted,
            ],
        ),
    ]);
    let body = payload.as_bytes();
    for denied in [&text_only, &revoked] {
        assert!(
            connector
                .quick_reply_selections(&sign(body), body, &menu, denied)
                .unwrap()
                .is_empty()
        );
    }
    assert!(matches!(
        connector.quick_reply_selections("sha256=xyz", body, &menu, &revoked),
        Err(Error::Authentication)
    ));
    assert!(matches!(
        connector.quick_reply_selections("sha256=xyz", body, &menu, &policy),
        Err(Error::Authentication)
    ));
    assert!(matches!(
        bot("1234", "9999").quick_reply_selections(&sign(body), body, &menu, &policy),
        Err(Error::WrongDestination)
    ));
    assert!(connector.events(&sign(body), body).unwrap().is_empty());
    assert_eq!(
        connector
            .quick_reply_selections(&sign(body), body, &menu, &policy)
            .unwrap(),
        [WhatsAppQuickReplySelection {
            event_id: "wamid.clicked".into(),
            button_id: "select_fast".into()
        }]
    );
    assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn native_list_bounds_and_signed_row_selection_are_distinct_from_buttons() {
    let (url, requests) = server(vec![(
        200,
        "",
        json!({"messages":[{"id":"wamid.list"}]}).to_string(),
    )]);
    let mut connector = bot("1234", "5678");
    connector.origin = url;
    let wrap = |messages| {
        json!({"object":"whatsapp_business_account","entry":[entry("1234","5678",messages)]})
            .to_string()
    };
    let body = wrap(vec![event("wamid.initial", "15125550100")]);
    let incoming = connector
        .events(&sign(body.as_bytes()), body.as_bytes())
        .unwrap();
    use crate::access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope};
    let command_rule = AccessRule {
        provider: crate::Provider::WhatsApp,
        conversation: incoming[0].conversation_id(),
        context: ContextScope::Main,
        sender: SenderScope::Exact(incoming[0].sender_id()),
        interaction: Interaction::Command,
    };
    let grants = [command_rule];
    let policy = AccessPolicy::new(&grants);
    let text_grants = [AccessRule {
        interaction: Interaction::Text,
        ..command_rule
    }];
    let text_only = AccessPolicy::new(&text_grants);
    let revoked = AccessPolicy::new(&[]);
    let ids = (0..11).map(|i| format!("row_{i}")).collect::<Vec<_>>();
    let rows = ids
        .iter()
        .map(|id| WhatsAppListRow {
            id,
            title: id,
            description: None,
        })
        .collect::<Vec<_>>();
    for denied in [&text_only, &revoked] {
        assert!(matches!(
            connector
                .reply_with_list(&incoming[0], "Choose", "Options", &rows[..1], denied)
                .await,
            Err(Error::Authentication)
        ));
    }
    assert!(requests.try_recv().is_err());
    let long_title = "x".repeat(25);
    let long_description = "x".repeat(73);
    for invalid in [
        vec![],
        rows.clone(),
        vec![rows[0], rows[0]],
        vec![WhatsAppListRow {
            title: &long_title,
            ..rows[0]
        }],
        vec![WhatsAppListRow {
            description: Some(&long_description),
            ..rows[0]
        }],
    ] {
        assert!(matches!(
            connector
                .reply_with_list(&incoming[0], "Choose", "Options", &invalid, &policy)
                .await,
            Err(Error::Configuration)
        ));
    }
    assert!(matches!(
        connector
            .reply_with_list(
                &incoming[0],
                "Choose",
                &"x".repeat(21),
                &rows[0..1],
                &policy
            )
            .await,
        Err(Error::Configuration)
    ));
    assert!(requests.try_recv().is_err());

    let mut accepted_rows = rows[..10].to_vec();
    accepted_rows[0].description = Some("First option");
    let list = connector
        .reply_with_list(&incoming[0], "Choose", "Options", &accepted_rows, &policy)
        .await
        .unwrap();
    assert_eq!(list.message_id(), "wamid.list");
    let req = requests.recv().unwrap();
    assert!(req.request.starts_with("POST /5678/messages "));
    let wire_rows = accepted_rows
        .iter()
        .map(|row| {
            let mut item = json!({"id":row.id,"title":row.title});
            if let Some(description) = row.description {
                item["description"] = json!(description);
            }
            item
        })
        .collect::<Vec<_>>();
    assert_eq!(
        req.body,
        json!({
            "messaging_product":"whatsapp","recipient_type":"individual",
            "to":"15125550100","context":{"message_id":"wamid.initial"},"type":"interactive",
            "interactive":{"type":"list","body":{"text":"Choose"},
              "action":{"button":"Options","sections":[{"rows":wire_rows}]}}
        })
    );
    let click = |event_id, actor, quoted, kind: &str, row| {
        json!({"id":event_id,"from":actor,"type":"interactive","context":{"id":quoted},
            "interactive":{"type":kind,(kind):{"id":row}}})
    };
    let valid = click(
        "wamid.valid",
        "15125550100",
        "wamid.list",
        "list_reply",
        "row_9",
    );
    let body = wrap(vec![
        click(
            "wamid.button",
            "15125550100",
            "wamid.list",
            "button_reply",
            "row_9",
        ),
        click(
            "wamid.row",
            "15125550100",
            "wamid.list",
            "list_reply",
            "row_10",
        ),
        click(
            "wamid.actor",
            "15125550101",
            "wamid.list",
            "list_reply",
            "row_9",
        ),
        click(
            "wamid.prompt",
            "15125550100",
            "wamid.other",
            "list_reply",
            "row_9",
        ),
        valid.clone(),
        valid,
    ]);
    let body = body.as_bytes();
    for denied in [&text_only, &revoked] {
        assert!(
            connector
                .list_selections(&sign(body), body, &list, denied)
                .unwrap()
                .is_empty()
        );
    }
    assert!(matches!(
        connector.list_selections("sha256=xyz", body, &list, &revoked),
        Err(Error::Authentication)
    ));
    assert!(matches!(
        connector.list_selections("sha256=xyz", body, &list, &policy),
        Err(Error::Authentication)
    ));
    assert!(matches!(
        bot("1234", "9999").list_selections(&sign(body), body, &list, &policy),
        Err(Error::WrongDestination)
    ));
    assert!(connector.events(&sign(body), body).unwrap().is_empty());
    assert_eq!(
        connector
            .list_selections(&sign(body), body, &list, &policy)
            .unwrap(),
        [WhatsAppListSelection {
            event_id: "wamid.valid".into(),
            row_id: "row_9".into()
        }]
    );
    assert!(requests.try_recv().is_err());
}
