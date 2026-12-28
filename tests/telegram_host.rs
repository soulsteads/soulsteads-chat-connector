#![cfg(feature = "telegram")]

use axum::{Json, Router, extract::State, routing::post};
use serde_json::{Value, json};
use soulsteads_chat_connector::telegram::{
    ApprovalPreview, BotApi, BotInlineButton, BotMenu, BotMenuReply, BotText, BotTextEntity,
    BotTextFormat,
};
use tokio::{net::TcpListener, sync::mpsc};

async fn fixture() -> (
    String,
    mpsc::Receiver<(String, Value)>,
    tokio::task::JoinHandle<()>,
) {
    let (tx, rx) = mpsc::channel::<(String, Value)>(8);
    let app = Router::new()
        .route(
            "/botfixture/{operation}",
            post(
                |axum::extract::Path(operation): axum::extract::Path<String>,
                 State(tx): State<mpsc::Sender<(String, Value)>>,
                 Json(body): Json<Value>| async move {
                    tx.send((operation, body)).await.unwrap();
                    Json(json!({"ok":true,"result":{"message_id":29}}))
                },
            ),
        )
        .with_state(tx);
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", peer.local_addr().unwrap());
    let peer = tokio::spawn(async move { axum::serve(peer, app).await.unwrap() });
    (base, rx, peer)
}

#[tokio::test]
async fn host_text_operations_preserve_topic_parent_format_and_receipt() {
    let (base, mut rx, peer) = fixture().await;
    let bot = BotApi::new(&base, "fixture");

    let receipt = bot
        .send_text(BotText {
            chat: "-42",
            text: "<b>hello</b>",
            topic: None,
            reply_to: Some(17),
            disable_link_preview: true,
            format: BotTextFormat::Html,
        })
        .await
        .unwrap();
    assert!(receipt.acknowledged);
    assert_eq!(receipt.result["message_id"], 29);
    assert_eq!(
        rx.recv().await.unwrap(),
        (
            "sendMessage".into(),
            json!({
                "chat_id":"-42","text":"<b>hello</b>","reply_to_message_id":17,"parse_mode":"HTML",
                "link_preview_options":{"is_disabled":true}
            })
        )
    );

    let entities = [BotTextEntity {
        kind: "pre",
        start: 4,
        end: 5,
        url: None,
        language: Some("rust".into()),
    }];
    bot.send_text(BotText {
        chat: "-42",
        text: "😀x",
        topic: Some(5),
        reply_to: None,
        disable_link_preview: false,
        format: BotTextFormat::Entities(&entities),
    })
    .await
    .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        (
            "sendMessage".into(),
            json!({
                "chat_id":"-42","text":"😀x","message_thread_id":5,
                "entities":[{"type":"pre","offset":2,"length":1,"language":"rust"}]
            })
        )
    );
    bot.edit_text("-42", 29, "updated", BotTextFormat::Plain)
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        (
            "editMessageText".into(),
            json!({
                "chat_id":"-42","message_id":29,"text":"updated"
            })
        )
    );
    bot.delete_message("-42", 29).await.unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        (
            "deleteMessage".into(),
            json!({"chat_id":"-42","message_id":29})
        )
    );
    assert!(rx.try_recv().is_err());
    peer.abort();
}

#[tokio::test]
async fn host_menu_operations_preserve_keyboard_reply_and_private_updates() {
    let (base, mut rx, peer) = fixture().await;
    let bot = BotApi::new(&base, "fixture");
    let rows = [vec![BotInlineButton {
        label: "Allow",
        callback: "fixture-allow",
    }]];
    let menu = BotMenu {
        chat: 42,
        topic: Some(5),
        text: "Choose",
        reply_to: Some(BotMenuReply {
            id: 17,
            allow_missing: false,
        }),
        keyboard: Some(&rows),
        disable_link_preview: true,
    };
    assert!(
        matches!(bot.send_menu_preview(menu).await.unwrap(), ApprovalPreview::Sent(value) if value["message_id"] == 29)
    );
    let keyboard = json!({"inline_keyboard":[[{"text":"Allow","callback_data":"fixture-allow"}]]});
    assert_eq!(
        rx.recv().await.unwrap(),
        (
            "sendMessage".into(),
            json!({
                "chat_id":42,"text":"Choose","message_thread_id":5,
                "reply_parameters":{"message_id":17,"allow_sending_without_reply":false},
                "reply_markup":keyboard,"link_preview_options":{"is_disabled":true}
            })
        )
    );
    assert!(menu.matches_content(&json!({"text":"Choose","reply_markup":keyboard})));
    assert!(!menu.matches_content(&json!({"text":"Choose","reply_markup":{"inline_keyboard":[]}})));
    bot.answer_callback("fixture-callback", None).await.unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        (
            "answerCallbackQuery".into(),
            json!({"callback_query_id":"fixture-callback"})
        )
    );
    bot.edit_menu_text(42, 29, "Done").await.unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        (
            "editMessageText".into(),
            json!({"chat_id":42,"message_id":29,"text":"Done","reply_markup":{"inline_keyboard":[]}})
        )
    );
    bot.clear_menu(42, 29).await.unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        (
            "editMessageReplyMarkup".into(),
            json!({"chat_id":42,"message_id":29,"reply_markup":{"inline_keyboard":[]}})
        )
    );
    assert!(rx.try_recv().is_err());
    peer.abort();
}
