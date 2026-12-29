use super::*;
use crate::{
    ChatContext,
    access::{AccessPolicy, Interaction},
    test_support::server,
};
use serde_json::json;

fn entity(offset: u64, length: u64) -> Value {
    json!({"type":"mention","offset":offset,"length":length})
}

#[tokio::test]
async fn polling_preserves_raw_message_and_exposes_only_exact_mention_evidence() {
    let cases = vec![
        (
            "@BRIDGE help".into(),
            Some(json!([entity(0, 7)])),
            TelegramAddress::Leading { text: "help" },
        ),
        (
            " \t@Bridge help  ".into(),
            Some(json!([entity(2, 7)])),
            TelegramAddress::Leading { text: "help" },
        ),
        (
            "🙂 please ask @Bridge about this".into(),
            Some(json!([entity(14, 7)])),
            TelegramAddress::Inline,
        ),
        (
            "please help @bridge".into(),
            Some(json!([entity(12, 7)])),
            TelegramAddress::Inline,
        ),
        (
            "/reset @bridge".into(),
            Some(json!([entity(7, 7)])),
            TelegramAddress::Unaddressed,
        ),
        (
            "  /reset @bridge".into(),
            Some(json!([entity(9, 7)])),
            TelegramAddress::Unaddressed,
        ),
        (
            "@bridge /reset".into(),
            Some(json!([entity(0, 7)])),
            TelegramAddress::Leading { text: "/reset" },
        ),
        (
            "@bridge_other help".into(),
            Some(json!([entity(0, 7)])),
            TelegramAddress::Unaddressed,
        ),
        (
            "@other help".into(),
            Some(json!([entity(0, 6)])),
            TelegramAddress::Unaddressed,
        ),
        (
            "@bridge help".into(),
            None,
            TelegramAddress::Leading { text: "help" },
        ),
        (
            "@bridge help".into(),
            Some(Value::Null),
            TelegramAddress::Leading { text: "help" },
        ),
        (
            "@bridge_other help".into(),
            None,
            TelegramAddress::Unaddressed,
        ),
        (
            "please @bridge help".into(),
            None,
            TelegramAddress::Unaddressed,
        ),
        (
            "@bridge help".into(),
            Some(json!([])),
            TelegramAddress::Unaddressed,
        ),
        (
            "@bridge help".into(),
            Some(json!({"offset":0,"length":7})),
            TelegramAddress::Unaddressed,
        ),
        (
            "@bridge help".into(),
            Some(json!([entity(0, 0)])),
            TelegramAddress::Unaddressed,
        ),
        (
            "@bridge help".into(),
            Some(json!([entity(u64::MAX, 7)])),
            TelegramAddress::Unaddressed,
        ),
        (
            "@bridge help".into(),
            Some(json!([entity(0, u64::MAX)])),
            TelegramAddress::Unaddressed,
        ),
        (
            "@bridge help".into(),
            Some(json!([{"type":"mention","offset":-1,"length":7}])),
            TelegramAddress::Unaddressed,
        ),
        (
            "@bridge help".into(),
            Some(json!([{"type":"text_mention","offset":0,"length":7}])),
            TelegramAddress::Unaddressed,
        ),
        (
            "@bridge help".into(),
            Some(json!(vec![entity(0, 7); 129])),
            TelegramAddress::Unaddressed,
        ),
        (
            format!("@bridge {}", "x".repeat(MAX_TEXT_BYTES)),
            None,
            TelegramAddress::Unaddressed,
        ),
    ];
    let updates: Vec<_> = cases.iter().enumerate().map(|(index, (text, entities, _))| {
        let mut message = json!({"message_id":index+10,"chat":{"id":-100,"type":"supergroup"},
            "from":{"id":42,"is_bot":false},"is_topic_message":true,"message_thread_id":7,"text":text});
        if let Some(entities) = entities { message["entities"] = entities.clone(); }
        json!({"update_id":index+100,"message":message})
    }).collect();
    let (origin, calls) = server(vec![(
        200,
        "",
        json!({"ok":true,"result":updates}).to_string(),
    )]);
    let mut bot = Telegram::new("123:fixture").unwrap();
    bot.origin = origin;
    let batch = bot.poll(None, 0).await.unwrap();
    assert_eq!(batch.next_offset, Some(100 + cases.len() as i64));
    assert_eq!(batch.messages.len(), cases.len());
    let other = Telegram::new("456:fixture").unwrap();
    let denied = AccessPolicy::new(&[]);
    for (message, (text, _, expected)) in batch.messages.iter().zip(cases.iter()) {
        assert_eq!(
            bot.message_address(message, "bridge"),
            Ok(*expected),
            "{text:.80}"
        );
        assert_eq!(message.text(), text);
        assert_eq!(message.context(), ChatContext::Thread("7"));
        assert_eq!(message.conversation_id(), "-100");
        assert_eq!(message.sender_id(), "42");
        assert_eq!(
            bot.message_address(message, "another_bot"),
            Ok(TelegramAddress::Unaddressed)
        );
        assert_eq!(
            bot.message_address(message, ""),
            Ok(TelegramAddress::Unaddressed)
        );
        assert_eq!(
            bot.message_address(message, "@bridge"),
            Ok(TelegramAddress::Unaddressed)
        );
        assert_eq!(
            other.message_address(message, "bridge"),
            Err(Error::WrongDestination)
        );
        assert!(!denied.allows(message, Interaction::Command));
    }
    let request = calls.recv().unwrap();
    assert!(
        request
            .request
            .starts_with("POST /bot123:fixture/getUpdates ")
    );
    assert_eq!(request.body["allowed_updates"], json!(["message"]));
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn caption_entities_do_not_leak_into_text_or_accept_surrogate_splits() {
    let updates: Vec<_> = [
        (None, Some(json!([entity(3, 7)])), TelegramAddress::Inline),
        (
            None,
            Some(json!([entity(1, 7)])),
            TelegramAddress::Unaddressed,
        ),
        (
            None,
            Some(json!([entity(100, 7)])),
            TelegramAddress::Unaddressed,
        ),
        (
            Some("🙂 @bridge help"),
            Some(json!([entity(3, 7)])),
            TelegramAddress::Unaddressed,
        ),
        (
            Some("  "),
            Some(json!([entity(3, 7)])),
            TelegramAddress::Unaddressed,
        ),
    ]
    .iter()
    .enumerate()
    .map(|(index, (text, caption_entities, _))| {
        let mut message = json!({"message_id":index+10,"chat":{"id":-100,"type":"group"},
            "from":{"id":42,"is_bot":false},"caption":"🙂 @bridge help",
            "document":{"file_id":"fixture","file_name":"example.txt","file_size":9},
            "caption_entities":caption_entities});
        if let Some(text) = text {
            message["text"] = json!(text);
        }
        json!({"update_id":index+100,"message":message})
    })
    .collect();
    let (origin, calls) = server(vec![(
        200,
        "",
        json!({"ok":true,"result":updates}).to_string(),
    )]);
    let mut bot = Telegram::new("123:fixture").unwrap();
    bot.origin = origin;
    let batch = bot.poll(None, 0).await.unwrap();
    assert_eq!(batch.messages.len(), 5);
    assert_eq!(batch.next_offset, Some(105));
    for (message, expected) in batch.messages.iter().zip([
        TelegramAddress::Inline,
        TelegramAddress::Unaddressed,
        TelegramAddress::Unaddressed,
        TelegramAddress::Unaddressed,
        TelegramAddress::Unaddressed,
    ]) {
        assert_eq!(message.text(), "🙂 @bridge help");
        assert!(message.attachment().is_some());
        assert_eq!(bot.message_address(message, "bridge"), Ok(expected));
    }
    assert!(
        calls
            .recv()
            .unwrap()
            .request
            .starts_with("POST /bot123:fixture/getUpdates ")
    );
    // Classification never downloads the document or sends a reply.
    assert!(calls.try_recv().is_err());
}

#[test]
fn command_address_preserves_legacy_matching_and_arguments() {
    use TelegramCommandAddress::*;
    assert_eq!(
        parse_command_address(" /start@BoT  one ", "bot"),
        Addressed {
            command: "/start",
            suffix: "  one"
        }
    );
    assert_eq!(parse_command_address("/start@other one", "bot"), OtherBot);
    assert_eq!(parse_command_address("/start@bot", ""), OtherBot);
    for text in [
        "/start",
        "/@bot",
        "/bad-name@bot",
        "hello @bot",
        "/start @bot",
    ] {
        assert_eq!(parse_command_address(text, "bot"), Unaddressed);
    }
    assert_eq!(parse_command_address("/start@bot@other", "bot"), OtherBot);
    assert_eq!(parse_command_address("/é@bot", "bot"), Unaddressed);
}
