#![cfg(feature = "telegram")]

use axum::{Json, Router, extract::Path, routing::post};
use serde_json::{Value, json};
use soulsteads_chat_connector::telegram::{
    BotApi, BotCommand, BotMenu, BotPrivateMenuOutcome, BotPrivateMenuScope, BotUpdate,
    TelegramApprovalDecision,
};

#[tokio::test]
async fn typed_poll_retains_batch_order_sparse_coordinates_and_callback_fields() {
    let (base, peer) = fixture(|method, body| match method {
        "getUpdates" if body["offset"] == 6 => {
            assert_eq!(body, json!({"offset":6,"timeout":30,"allowed_updates":["message","callback_query"]}));
            json!({"ok":true,"result":[
                {"update_id":9,"message":{"message_id":3,"chat":{"id":-20,"type":"supergroup"},
                    "is_topic_message":true,"message_thread_id":7,"from":{"id":3,"is_bot":false},
                    "reply_to_message":{"message_id":2,"from":{"id":123,"is_bot":true}},
                    "caption":"😀 @MyBot write","caption_entities":[{"type":"mention","offset":3,"length":6}],
                    "photo":[{"file_id":"small","file_size":1},{"file_id":"large","file_size":8}],
                    "document":{"file_id":"animation"},"animation":{"file_id":"animation","file_name":"clip.mp4"}}},
                {"update_id":7,"unknown":{}},
                {"update_id":8,"callback_query":{"id":"pressed","from":{"id":3,"is_bot":false},"data":"opaque",
                     "message":{"message_id":4,"chat":{"id":3,"type":"private"},"date":0,"message_thread_id":null}}},
                {"update_id":10,"callback_query":null},
                {"update_id":"11"}
            ]})
        }
        "getUpdates" if body["offset"] == 10 => json!({"result":[]}),
        "getUpdates" => json!({"ok":true,"result":{}}),
        _ => panic!("unexpected synthetic request"),
    }).await;
    let bot = BotApi::new(&base, "fixture");
    let batch = bot.poll_updates(Some(6), 30, true).await.unwrap();
    assert!(batch.acknowledged);
    let updates = batch.updates.unwrap();
    assert_eq!(
        updates.iter().map(|update| update.id).collect::<Vec<_>>(),
        [Some(9), Some(7), Some(8), Some(10), None]
    );
    let message = updates[0].message.as_ref().unwrap();
    assert_eq!(
        message.context.chat_id.as_ref().unwrap().as_i64(),
        Some(-20)
    );
    assert_eq!(
        message.context.thread_id.as_ref().unwrap().as_i64(),
        Some(7)
    );
    let reply = message.reply.as_ref().unwrap();
    assert_eq!(reply.message_id.as_ref().unwrap().as_i64(), Some(2));
    assert_eq!(reply.sender.is_bot, Some(true));
    assert_eq!(reply.sender.id.as_ref().unwrap().as_i64(), Some(123));
    assert!(message.text.has_caption);
    assert_eq!(message.text.mentions("mybot"), (true, None));
    assert_eq!(
        message
            .attachments
            .iter()
            .map(|file| file.file_id.as_str())
            .collect::<Vec<_>>(),
        ["large", "animation"]
    );
    assert!(updates[1].message.is_none());
    let callback = updates[2].callback.as_ref().unwrap();
    assert_eq!(callback.id.as_deref(), Some("pressed"));
    assert_eq!(callback.data.as_deref(), Some("opaque"));
    assert_eq!(callback.message.as_ref().unwrap().date, Some(0));
    assert!(callback.message.as_ref().unwrap().thread_id_present);
    assert!(
        updates[3].callback.is_some(),
        "even null callback preserves branch priority"
    );
    let batch = bot.poll_updates(Some(10), 30, true).await.unwrap();
    assert!(!batch.acknowledged && batch.updates.unwrap().is_empty());
    let batch = bot.poll_updates(None, 0, false).await.unwrap();
    assert!(batch.acknowledged && batch.updates.is_none());
    peer.abort();
}

fn host_reaction(id: i64, old: Value, new: Value) -> Value {
    json!({"update_id":id,"message_reaction":{
        "chat":{"id":-20,"type":"supergroup"},"message_id":41,
        "user":{"id":3,"is_bot":false},"date":1712345678,
        "old_reaction":old,"new_reaction":new
    }})
}

#[tokio::test]
async fn host_approval_reactions_share_the_existing_poll_and_preserve_provider_rows() {
    let up = json!([{"type":"emoji","emoji":"👍"}]);
    let down = json!([{"type":"emoji","emoji":"👎"}]);
    let thumbs_up = up.clone();
    let reaction = move |id| host_reaction(id, json!([]), thumbs_up.clone());
    let mut anonymous = reaction(13);
    anonymous["message_reaction"]["actor_chat"] = json!({"id":-20});
    let mut bot = reaction(14);
    bot["message_reaction"]["user"]["is_bot"] = json!(true);
    let mut conflicting = reaction(17);
    conflicting["callback_query"] = Value::Null;
    let mut count = reaction(18);
    count["message_reaction_count"] = json!({"chat":{"id":-20},"message_id":41});
    let mut private_mismatch = reaction(19);
    private_mismatch["message_reaction"]["chat"] = json!({"id":4,"type":"private"});
    let mut invalid_date = reaction(20);
    invalid_date["message_reaction"]["date"] = json!(0);
    let rows = json!([
        reaction(9),
        {"update_id":7,"message":{"message_id":3,"chat":{"id":-20,"type":"supergroup"},"from":{"id":3,"is_bot":false},"text":"fixture"}},
        {"update_id":8,"callback_query":{"id":"fixture-click","from":{"id":3,"is_bot":false},"data":"opaque"}},
        host_reaction(10,json!([]),down.clone()),
        reaction(11),reaction(11),
        {"update_id":12,"message_reaction_count":{"chat":{"id":-20},"message_id":41}},
        anonymous,bot,host_reaction(15,up.clone(),json!([])),
        host_reaction(16,up.clone(),down.clone()),conflicting,count,private_mismatch,invalid_date,
        reaction(5),{"update_id":"21"},host_reaction(22,json!([]),json!([{"type":"emoji","emoji":"👍"},{"type":"emoji","emoji":"👎"}])),
        {"update_id":23,"callback_query":{"id":"fixture-model","from":{"id":3,"is_bot":false},"data":"sm:fixture:1"}},
        {"update_id":24,"callback_query":{"id":"fixture-approve","from":{"id":3,"is_bot":false},"data":"ap:a:00000000-0000-4000-8000-000000000001"}},
        {"update_id":25,"callback_query":{"id":"fixture-generic","from":{"id":3,"is_bot":false},"data":"sc1:fixture"}}
    ]);
    let (base, peer) = fixture(move |method, body| {
        assert_eq!(method,"getUpdates");
        match body["offset"].as_i64() {
            Some(6) => {
                assert_eq!(body,json!({"timeout":30,"offset":6,"allowed_updates":["message","callback_query","message_reaction"]}));
                json!({"ok":true,"result":rows.clone()})
            }
            Some(30) => {
                assert_eq!(body["allowed_updates"],json!(["message","callback_query"]));
                json!({"ok":true,"result":[reaction(31)]})
            }
            Some(40) => {
                assert_eq!(body["allowed_updates"],json!(["message","message_reaction"]));
                json!({"result":[reaction(41)]})
            }
            Some(60) => {
                assert_eq!(body["allowed_updates"], json!(["message", "message_reaction"]));
                json!({"ok":true,"error_code":429,"result":[reaction(61)]})
            }
            Some(50) => {
                assert_eq!(body["allowed_updates"],json!(["message","message_reaction"]));
                json!({"ok":true,"result":{}})
            }
            _ => panic!("unexpected synthetic offset"),
        }
    }).await;
    let bot = BotApi::new(&base, "fixture");
    let batch = bot
        .poll_updates_with_approval_reactions(Some(6), 30, true, true)
        .await
        .unwrap();
    assert!(batch.acknowledged);
    let updates = batch.updates.unwrap();
    assert_eq!(
        updates.iter().map(|row| row.update.id).collect::<Vec<_>>(),
        [
            Some(9),
            Some(7),
            Some(8),
            Some(10),
            Some(11),
            Some(11),
            Some(12),
            Some(13),
            Some(14),
            Some(15),
            Some(16),
            Some(17),
            Some(18),
            Some(19),
            Some(20),
            Some(5),
            None,
            Some(22),
            Some(23),
            Some(24),
            Some(25)
        ]
    );
    assert!(updates[1].update.message.is_some());
    assert_eq!(
        updates
            .iter()
            .skip(18)
            .map(|row| row.update.callback.as_ref().unwrap().data.as_deref())
            .collect::<Vec<_>>(),
        [
            Some("sm:fixture:1"),
            Some("ap:a:00000000-0000-4000-8000-000000000001"),
            Some("sc1:fixture")
        ]
    );
    assert_eq!(
        updates[2].update.callback.as_ref().unwrap().data.as_deref(),
        Some("opaque")
    );
    assert!(
        updates[11].update.callback.is_some(),
        "null callback still preserves branch presence"
    );
    let approved = updates[0].reaction.as_ref().unwrap();
    assert_eq!(approved.source(), (-20, 41));
    assert_eq!(approved.actor_id(), 3);
    assert_eq!(approved.update_id(), 9);
    assert_eq!(approved.occurred_at_unix(), 1712345678);
    assert!(approved.is_group());
    assert_eq!(approved.decision(), TelegramApprovalDecision::Approve);
    assert_eq!(
        updates[3].reaction.as_ref().unwrap().decision(),
        TelegramApprovalDecision::Deny
    );
    assert!(
        updates
            .iter()
            .enumerate()
            .all(|(i, row)| matches!(i, 0 | 3) || row.reaction.is_none())
    );
    let off = bot
        .poll_updates_with_approval_reactions(Some(30), 30, true, false)
        .await
        .unwrap();
    assert!(off.acknowledged);
    assert!(off.updates.unwrap()[0].reaction.is_none());
    let unack = bot
        .poll_updates_with_approval_reactions(Some(40), 30, false, true)
        .await
        .unwrap();
    assert!(!unack.acknowledged);
    let unack = unack.updates.unwrap();
    assert_eq!(unack[0].update.id, Some(41));
    assert!(unack[0].reaction.is_none());
    let nonarray = bot
        .poll_updates_with_approval_reactions(Some(50), 30, false, true)
        .await
        .unwrap();
    assert!(nonarray.acknowledged && nonarray.updates.is_none());
    let contradictory = bot
        .poll_updates_with_approval_reactions(Some(60), 30, false, true)
        .await
        .unwrap();
    assert!(
        contradictory.acknowledged,
        "legacy acknowledgement remains unchanged"
    );
    let contradictory = contradictory.updates.unwrap();
    assert_eq!(contradictory[0].update.id, Some(61));
    assert!(contradictory[0].reaction.is_none());

    peer.abort();
}

#[tokio::test]
async fn host_poll_only_types_single_event_reaction_updates() {
    let reaction = |id| host_reaction(id, json!([]), json!([{"type":"emoji","emoji":"👍"}]));
    let mut edited = reaction(52);
    edited["edited_message"] = json!({"message_id":41,"chat":{"id":-20,"type":"supergroup"}});
    let mut unknown = reaction(51);
    unknown["future_update"] = Value::Null;
    let mut callback = reaction(53);
    callback["callback_query"] = json!({"id":"fixture-click","data":"opaque"});
    let rows = json!([reaction(50), edited, unknown, callback]);
    let (base, peer) = fixture(move |method, _| {
        assert_eq!(method, "getUpdates");
        json!({"ok":true,"result":rows.clone()})
    })
    .await;
    let batch = BotApi::new(&base, "fixture")
        .poll_updates_with_approval_reactions(Some(50), 0, true, true)
        .await
        .unwrap();
    peer.abort();

    assert!(batch.acknowledged);
    let updates = batch.updates.unwrap();
    assert_eq!(
        updates.iter().map(|row| row.update.id).collect::<Vec<_>>(),
        [Some(50), Some(52), Some(51), Some(53)]
    );
    assert_eq!(updates[0].reaction.as_ref().unwrap().update_id(), 50);
    for row in &updates[1..] {
        assert!(row.reaction.is_none(), "mixed update {:?}", row.update.id);
    }
    let callback = updates[3].update.callback.as_ref().unwrap();
    assert_eq!(callback.id.as_deref(), Some("fixture-click"));
    assert_eq!(callback.data.as_deref(), Some("opaque"));
}

#[tokio::test]
async fn host_poll_requires_well_formed_reaction_entries() {
    let up = json!({"type":"emoji","emoji":"👍"});
    let retained = |id, item: Value| host_reaction(id, json!([item]), json!([item, up]));
    let rows = json!([
        retained(60, json!({"type":"emoji","emoji":"❤"})),
        retained(61, json!({"type":"custom_emoji","custom_emoji_id":"123"})),
        retained(62, json!({"type":"paid"})),
        retained(63, Value::Null),
        retained(64, json!({"type":"custom_emoji"})),
        host_reaction(
            65,
            json!([]),
            json!([{"type":"emoji","emoji":"👍","custom_emoji_id":"123"}])
        ),
    ]);
    let (base, peer) = fixture(move |method, _| {
        assert_eq!(method, "getUpdates");
        json!({"ok":true,"result":rows.clone()})
    })
    .await;
    let batch = BotApi::new(&base, "fixture")
        .poll_updates_with_approval_reactions(Some(60), 0, false, true)
        .await
        .unwrap();
    peer.abort();

    assert!(batch.acknowledged);
    let updates = batch.updates.unwrap();
    assert_eq!(updates.len(), 6);
    for (row, id) in updates.iter().zip(60..66) {
        assert_eq!(row.update.id, Some(id));
        assert_eq!(row.reaction.is_some(), id < 63, "reaction shape for {id}");
    }
}

#[tokio::test]
async fn startup_identity_accepts_legacy_scalar_values_without_readiness_proof() {
    let (base, peer) = fixture(|method, body| {
        assert_eq!((method, body), ("getMe", json!({})));
        json!({"result":{"id":"123","username":67,"is_bot":true}})
    })
    .await;
    let bot = BotApi::new(&base, "fixture");
    let identity = bot.identity().await.unwrap();
    assert_eq!(identity.id.unwrap().to_string(), "123");
    assert_eq!(identity.username.unwrap().to_string(), "67");
    assert!(bot.check_polling().await.is_err());
    peer.abort();
}

#[tokio::test]
async fn typed_receipt_retains_permissive_id_separately_from_exact_menu_echo() {
    let (base, peer) = fixture(|method, body| {
        assert_eq!(method, "sendMessage");
        assert_eq!(body["chat_id"], 9_007_199_254_740_993_i64);
        json!({"result":{"message_id":"17","text":"Choose","chat":{"type":"private","id":9_007_199_254_740_993_i64},"reply_markup":{} }})
    }).await;
    let bot = BotApi::new(&base, "fixture");
    let menu = BotMenu {
        chat: 9_007_199_254_740_993_i64,
        topic: None,
        text: "Choose",
        reply_to: None,
        keyboard: None,
        disable_link_preview: false,
    };
    let receipt = bot.send_menu(menu).await.unwrap().message_receipt();
    assert!(!receipt.acknowledged);
    let id = receipt.message.message_id.as_ref().unwrap();
    assert_eq!(id.to_string(), "17");
    assert_eq!(id.as_i64(), None);
    assert_eq!(
        receipt.message.chat_id.as_ref().unwrap().as_i64(),
        Some(menu.chat)
    );
    assert!(!menu.matches_receipt(&receipt));
    peer.abort();
}

async fn fixture(
    response: impl Fn(&str, Value) -> Value + Clone + Send + Sync + 'static,
) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new().route(
        "/botfixture/{method}",
        post(move |Path(method): Path<String>, Json(body): Json<Value>| {
            let response = response.clone();
            async move { Json(response(&method, body)) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, peer)
}

#[test]
fn legacy_message_projection_keeps_values_not_used_for_authority() {
    use soulsteads_chat_connector::telegram::BotLegacyMessage;
    let input = json!({"chat":{"id":42,"type":false,"is_forum":true},"from":{"id":"9"},
        "text":"  wire text  ","is_topic_message":true,"message_thread_id":3.5,
        "reply_to_message":{"message_id":"legacy-id","from":{"id":null,"is_bot":true}}});
    let message = BotLegacyMessage::decode(&input);
    assert_eq!(message.room, "42");
    assert_eq!(message.user, "9");
    assert_eq!(message.text, "  wire text  ");
    assert_eq!(message.topic.unwrap().to_string(), "3.5");
    assert_eq!(message.reply_id, "legacy-id");
    assert_eq!(message.reply_user.as_deref(), Some(""));
    assert!(message.reply_is_bot);
    assert_eq!(message.chat_type, false);
    assert!(message.is_forum_topic);
    assert!(!message.direct);
}

#[tokio::test]
async fn typed_command_scope_preserves_numeric_chat_and_exact_readback() {
    use soulsteads_chat_connector::telegram::{BotCommand, BotCommandScope, BotCommandSource};
    let chat = 9_007_199_254_740_993_i64;
    let (base, peer) = fixture(move |method, body| {
        let query = json!({"scope":{"type":"chat","chat_id":chat},"language_code":"en"});
        let mut write = query.clone();
        write["commands"] = json!([{"command":"help","description":"Help"}]);
        match method {
            "getMyCommands" => {
                assert_eq!(body, query);
                json!({"ok":true,"result":[{"command":"help","description":"Help","unexpected":0}]})
            }
            "setMyCommands" => {
                assert_eq!(body, write);
                json!({"ok":true,"result":true})
            }
            _ => panic!("unexpected synthetic command request"),
        }
    })
    .await;
    let bot = BotApi::new(&base, "fixture");
    let source = BotCommandSource {
        scope: BotCommandScope::Chat(chat),
        language: Some("en"),
    };
    let commands = [BotCommand {
        name: "help",
        description: "Help",
    }];
    let api = bot.command_menu().unwrap();
    let read = api.read(source).await.unwrap();
    assert!(!read.is_empty());
    assert!(!read.matches(&commands));
    api.write(source, &commands).await.unwrap();
    peer.abort();
}

#[test]
fn menu_choice_requires_exact_bot_privacy_actor_and_topic() {
    let base = json!({"callback_query":{"id":"opaque","data":"handle","from":{"id":42,"is_bot":false},
        "message":{"message_id":7,"chat":{"id":42,"type":"private"},"date":1,
            "from":{"id":99,"is_bot":true}}}});
    let update = BotUpdate::decode(&base);
    let choice = update
        .callback
        .as_ref()
        .unwrap()
        .inline_menu_choice("99")
        .unwrap();
    assert_eq!(
        (choice.actor, choice.menu.chat.id, choice.menu.id),
        (42, 42, 7)
    );
    assert!(choice.menu.chat.private);
    assert_eq!(choice.menu.chat.topic, None);
    assert_eq!(choice.data, "handle");

    for (path, value) in [
        ("/callback_query/message/from/id", json!(98)),
        ("/callback_query/message/date", json!(0)),
        ("/callback_query/from/id", json!(43)),
        ("/callback_query/from/is_bot", json!(true)),
        ("/callback_query/message/chat/type", json!("channel")),
    ] {
        let mut bad = base.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(
            BotUpdate::decode(&bad)
                .callback
                .unwrap()
                .inline_menu_choice("99")
                .is_none()
        );
    }
    let mut topic = base;
    topic["callback_query"]["message"]["message_thread_id"] = json!(12);
    assert!(
        BotUpdate::decode(&topic)
            .callback
            .unwrap()
            .inline_menu_choice("99")
            .is_none()
    );
    topic["callback_query"]["message"]["is_topic_message"] = json!(true);
    let update = BotUpdate::decode(&topic);
    assert_eq!(
        update
            .callback
            .unwrap()
            .inline_menu_choice("99")
            .unwrap()
            .menu
            .chat
            .topic,
        Some(12)
    );
}

#[tokio::test]
async fn private_registration_reads_all_inherited_scopes_then_writes_and_confirms_once() {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(Vec::new()));
    let calls = seen.clone();
    let (base, peer) = fixture(move |method, body| {
        let mut calls = calls.lock().unwrap();
        calls.push((method.to_owned(), body));
        match calls.len() {
            1..=6 => json!({"ok":true,"result":[]}),
            7 => json!({"ok":true,"result":true}),
            8 | 9 => json!({"ok":true,"result":[{"command":"help","description":"Read help"}]}),
            _ => panic!("unexpected registration request"),
        }
    })
    .await;
    let api = BotApi::new(&base, "fixture");
    let menu = api.command_menu().unwrap();
    let target = BotPrivateMenuScope::new(42, "en").unwrap();
    assert!(BotPrivateMenuScope::new(42, "en-US").is_none());
    assert!(BotPrivateMenuScope::new(42, "zz").is_none());
    let commands = [BotCommand {
        name: "help",
        description: "Read help",
    }];
    assert_eq!(
        menu.install_private_if_absent(&target, &commands)
            .await
            .unwrap(),
        BotPrivateMenuOutcome::Installed
    );
    assert_eq!(
        menu.install_private_if_absent(&target, &commands)
            .await
            .unwrap(),
        BotPrivateMenuOutcome::Preserved
    );
    let calls = seen.lock().unwrap();
    let reads = [
        json!({"scope":{"type":"chat","chat_id":42},"language_code":"en"}),
        json!({"scope":{"type":"chat","chat_id":42}}),
        json!({"scope":{"type":"all_private_chats"},"language_code":"en"}),
        json!({"scope":{"type":"all_private_chats"}}),
        json!({"scope":{"type":"default"},"language_code":"en"}),
        json!({"scope":{"type":"default"}}),
    ];
    for (call, query) in calls[..6].iter().zip(&reads) {
        assert_eq!(call, &("getMyCommands".into(), query.clone()));
    }
    let mut write = reads[0].clone();
    write["commands"] = json!([{"command":"help","description":"Read help"}]);
    assert_eq!(calls[6], ("setMyCommands".into(), write));
    assert_eq!(calls[7], ("getMyCommands".into(), reads[0].clone()));
    assert_eq!(calls[8], ("getMyCommands".into(), reads[0].clone()));
    peer.abort();
}

#[tokio::test]
async fn text_fallback_requires_opt_in_and_only_retries_known_rejections() {
    use soulsteads_chat_connector::telegram::{BotText, BotTextFallback, BotTextFormat};
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(Vec::new()));
    let capture = seen.clone();
    let (base, peer) = error_fixture(move |_, body| {
        let mut seen = capture.lock().unwrap();
        seen.push(body.clone());
        match seen.len() {
            1 => json!({"ok":false,"error_code":400,"description":"Bad Request: can't parse entities: unsupported start tag"}),
            2 => json!({"ok":false,"error_code":400,"description":"Bad Request: message to be replied not found"}),
            _ => json!({"ok":true,"result":{"message_id":17}}),
        }
    }).await;
    let bot = BotApi::new(&base, "fixture");
    let message = BotText {
        chat: "42",
        text: "<b>hello</b>",
        topic: Some(5),
        reply_to: Some(8),
        disable_link_preview: true,
        format: BotTextFormat::Html,
    };
    let reply = bot
        .send_text_with_fallback(
            message,
            "hello",
            BotTextFallback {
                invalid_html_to_plain: true,
                missing_reply_to_unanchored: true,
            },
        )
        .await
        .unwrap();
    assert!(reply.acknowledged);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0]["parse_mode"], "HTML");
    assert_eq!(seen[1]["text"], "hello");
    assert_eq!(seen[1]["reply_to_message_id"], 8);
    assert!(seen[2].get("reply_to_message_id").is_none());
    assert_eq!(seen[2]["message_thread_id"], 5);
    assert_eq!(seen[2]["chat_id"], "42");
    peer.abort();
}

#[tokio::test]
async fn text_fallback_never_retries_disabled_or_unacknowledged_results() {
    use soulsteads_chat_connector::telegram::{BotText, BotTextFallback, BotTextFormat};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let count = Arc::new(AtomicUsize::new(0));
    let capture = count.clone();
    let (base, peer) = error_fixture(move |_, _| {
        match capture.fetch_add(1, Ordering::SeqCst) {
            0 => json!({"ok":false,"error_code":400,"description":"Bad Request: message to be replied not found"}),
            _ => json!({"result":{"message_id":4}}),
        }
    }).await;
    let bot = BotApi::new(&base, "fixture");
    let message = BotText {
        chat: "42",
        text: "hello",
        topic: None,
        reply_to: Some(8),
        disable_link_preview: false,
        format: BotTextFormat::Plain,
    };
    assert!(
        bot.send_text_with_fallback(message, "hello", BotTextFallback::default())
            .await
            .is_err()
    );
    let reply = bot
        .send_text_with_fallback(
            message,
            "hello",
            BotTextFallback {
                invalid_html_to_plain: true,
                missing_reply_to_unanchored: true,
            },
        )
        .await
        .unwrap();
    assert!(!reply.acknowledged);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    peer.abort();
}

async fn error_fixture(
    response: impl Fn(&str, Value) -> Value + Clone + Send + Sync + 'static,
) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new().route(
        "/botfixture/{method}",
        post(move |Path(method): Path<String>, Json(body): Json<Value>| {
            let response = response.clone();
            async move {
                let value = response(&method, body);
                let status = if value["ok"] == false {
                    axum::http::StatusCode::BAD_REQUEST
                } else {
                    axum::http::StatusCode::OK
                };
                (status, Json(value))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, peer)
}
