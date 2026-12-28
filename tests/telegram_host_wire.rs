#![cfg(feature = "telegram")]

use axum::{Json, Router, extract::Path, routing::post};
use serde_json::{Value, json};
use soulsteads_chat_connector::telegram::{BotApi, BotMenu};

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
