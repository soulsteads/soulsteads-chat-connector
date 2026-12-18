use super::*;
use crate::{
    access::{AccessRule, ContextScope, SenderScope},
    test_support::server,
};

fn callback(choice: &str) -> Value {
    json!({
        "id":"telegram-query-17","from":{"id":81,"is_bot":false},
        "message":{
            "message_id":385,"chat":{"id":-10055},"date":1720010100,
            "from":{"id":1,"is_bot":true},"is_topic_message":true,"message_thread_id":9
        },
        "data":format!("{PREFIX}{choice}")
    })
}

fn grant() -> AccessRule<'static> {
    AccessRule {
        provider: Provider::Telegram,
        conversation: "-10055",
        context: ContextScope::Thread("9"),
        sender: SenderScope::Exact("81"),
        interaction: Interaction::Command,
    }
}

fn inbound(bot: &Telegram) -> Message {
    bot.message(
        6,
        &json!({
            "chat":{"id":-10055},"from":{"id":81,"is_bot":false},"message_id":42,
            "message_thread_id":9,"is_topic_message":true,"text":"/reasoning"
        }),
    )
    .unwrap()
    .unwrap()
}

const CHOICES: [TelegramChoice<'static>; 2] = [
    TelegramChoice {
        id: "low",
        label: "Low",
    },
    TelegramChoice {
        id: "high",
        label: "High",
    },
];

#[tokio::test]
async fn keyboard_callback_ack_and_approval_share_one_authenticated_poll() {
    let good = callback("high");
    let reply = json!({"ok":true,"result":{
        "message_id":385,"chat":{"id":-10055},"date":1720010100,
        "from":{"id":1,"is_bot":true},"is_topic_message":true,"message_thread_id":9
    }});
    let mut wrong_thread = good.clone();
    wrong_thread["message"]["message_thread_id"] = json!(55);
    let mut wrong_actor = good.clone();
    wrong_actor["from"]["id"] = json!(82);
    let mut wrong_chat = good.clone();
    wrong_chat["message"]["chat"]["id"] = json!(-10057);
    let mut wrong_prompt = good.clone();
    wrong_prompt["message"]["message_id"] = json!(386);
    let updates = json!({"ok":true,"result":[
        {"update_id":5,"callback_query":good},
        {"update_id":7,"callback_query":good},
        {"update_id":7,"callback_query":good},
        {"update_id":8,"message":{
            "chat":{"id":-10055},"from":{"id":81,"is_bot":false},
            "message_id":99,"message_thread_id":9,"is_topic_message":true,"text":"/reasoning reset"
        }},
        {"update_id":9,"callback_query":wrong_thread},
        {"update_id":10,"callback_query":wrong_actor},
        {"update_id":11,"callback_query":wrong_chat},
        {"update_id":12,"callback_query":wrong_prompt},
        {"update_id":13,"callback_query":callback("unknown")},
        {"update_id":14,"message_reaction":{
            "chat":{"id":-10055},"message_id":620,"date":1720010101,
            "user":{"id":81,"is_bot":false},"old_reaction":[],
            "new_reaction":[{"type":"emoji","emoji":"👍"}]
        }},
        {"update_id":15,"message":{
            "chat":{"id":-10055},"from":{"id":81,"is_bot":false},
            "message_id":100,"message_thread_id":9,"is_topic_message":true,"text":"ordinary text"
        }}
    ]});
    let (url, calls) = server(vec![
        (200, "", reply.to_string()),
        (200, "", updates.to_string()),
        (200, "", json!({"ok":true,"result":true}).to_string()),
    ]);
    let mut bot = Telegram::new("1:fixture").unwrap();
    bot.origin = url;
    let to = inbound(&bot);
    let rules = [grant()];
    let policy = AccessPolicy::new(&rules);
    let pending = bot
        .post_choice_menu(&to, "Choose reasoning", &CHOICES, &policy)
        .await
        .unwrap();
    assert_eq!(pending.source(), (-10055, 385));
    let post = calls.recv().unwrap();
    assert!(post.request.starts_with("POST /bot1:fixture/sendMessage "));
    assert_eq!(post.body["chat_id"], -10055);
    assert_eq!(post.body["message_thread_id"], 9);
    assert_eq!(
        post.body["reply_parameters"],
        json!({"message_id":42,"allow_sending_without_reply":false})
    );
    assert_eq!(
        post.body["reply_markup"],
        json!({"inline_keyboard":[
            [{"text":"Low","callback_data":"sc1:low"}],
            [{"text":"High","callback_data":"sc1:high"}]
        ]})
    );

    let batch = bot.poll_interactive(Some(6), 5, true).await.unwrap();
    let poll = calls.recv().unwrap();
    assert!(poll.request.starts_with("POST /bot1:fixture/getUpdates "));
    assert_eq!(
        poll.body,
        json!({"timeout":5,"offset":6,"allowed_updates":["message","callback_query","message_reaction"]})
    );
    assert_eq!(batch.next_offset, Some(16));
    let [
        TelegramInteractiveEvent::Choice(first),
        TelegramInteractiveEvent::Message(reset),
        middle @ ..,
        TelegramInteractiveEvent::Reaction(reaction),
        TelegramInteractiveEvent::Message(last),
    ] = batch.events.as_slice()
    else {
        panic!("expected callback, reset, rejected choices, reaction, then text");
    };
    assert_eq!(first.update_id(), 7);
    assert_eq!(pending.admit(first, &policy), Ok("high"));
    assert_eq!(reset.text(), "/reasoning reset");
    assert_eq!(reset.event_id(), "8");
    assert_eq!(last.text(), "ordinary text");
    assert_eq!(reaction.source(), (-10055, 620));
    assert_eq!(middle.len(), 5);
    let mut denied = Vec::new();
    for event in middle {
        let TelegramInteractiveEvent::Choice(bad) = event else {
            panic!("expected a denied choice");
        };
        denied.push(bad);
        assert_eq!(pending.admit(bad, &policy), Err(Error::WrongDestination));
    }
    assert_eq!(
        pending.admit(first, &AccessPolicy::default()),
        Err(Error::WrongDestination)
    );
    let approval_only = [AccessRule {
        interaction: Interaction::Approval,
        ..grant()
    }];
    assert_eq!(
        pending.admit(first, &AccessPolicy::new(&approval_only)),
        Err(Error::WrongDestination)
    );
    let other = Telegram::new("2:fixture").unwrap();
    assert_eq!(
        other.acknowledge_choice(first).await,
        Err(Error::WrongDestination)
    );

    // Dismiss even for the denied actor. Acknowledgement carries no action.
    bot.acknowledge_choice(denied[1]).await.unwrap();
    let ack = calls.recv().unwrap();
    assert!(
        ack.request
            .starts_with("POST /bot1:fixture/answerCallbackQuery ")
    );
    assert_eq!(ack.body, json!({"callback_query_id":"telegram-query-17"}));
}

#[test]
fn rejects_unbound_or_malformed_native_payloads() {
    for (path, bad_value) in [
        ("/inline_message_id", json!("inline")),
        ("/game_short_name", json!("game")),
        ("/from/is_bot", json!(true)),
        ("/message/from/id", json!(23)),
        ("/message/date", json!(0)),
        ("/message/message_thread_id", Value::Null),
        ("/message/chat/id", json!(0)),
        ("/data", json!("another-feature")),
        ("/data", json!(format!("{PREFIX}{}", "a".repeat(49)))),
        ("/id", json!("not printable")),
    ] {
        let mut value = callback("high");
        match path {
            "/inline_message_id" => value["inline_message_id"] = bad_value,
            "/game_short_name" => value["game_short_name"] = bad_value,
            _ => *value.pointer_mut(path).unwrap() = bad_value,
        }
        assert!(parse_callback("1", 7, &value).is_none(), "{path}");
    }
    let mut value = callback("high");
    value["message"]["is_topic_message"] = Value::Null;
    value["message"]["message_thread_id"] = Value::Null;
    let main = parse_callback("1", 7, &value).unwrap();
    assert_eq!(main.topic, None);
}

#[tokio::test]
async fn rejects_invalid_menu_before_io_and_unconfirmed_receipt_after_send() {
    let (url, calls) = server(vec![(
        200,
        "",
        json!({"ok":true,"result":{
            "message_id":385,"chat":{"id":-10055},"date":1720010100,
            "is_topic_message":true,"message_thread_id":10
        }})
        .to_string(),
    )]);
    let mut bot = Telegram::new("1:fixture").unwrap();
    bot.origin = url;
    let to = inbound(&bot);
    let rules = [grant()];
    let policy = AccessPolicy::new(&rules);
    let oversized = "x".repeat(49);
    for bad in [
        vec![],
        vec![CHOICES[0], CHOICES[0]],
        vec![TelegramChoice {
            id: &oversized,
            label: "High",
        }],
        vec![TelegramChoice {
            id: "ok",
            label: "bad\nlabel",
        }],
    ] {
        assert!(matches!(
            bot.post_choice_menu(&to, "Choose", &bad, &policy).await,
            Err(Error::Configuration)
        ));
    }
    assert!(matches!(
        bot.post_choice_menu(&to, "Choose", &CHOICES, &AccessPolicy::default())
            .await,
        Err(Error::WrongDestination)
    ));
    assert!(calls.try_recv().is_err());
    assert!(matches!(
        bot.post_choice_menu(&to, "Choose", &CHOICES, &policy).await,
        Err(Error::Payload)
    ));
    assert!(
        calls
            .recv()
            .unwrap()
            .request
            .starts_with("POST /bot1:fixture/sendMessage ")
    );
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn main_chat_menu_does_not_request_reactions_or_add_a_thread() {
    let mut selected = callback("low");
    selected["message"]
        .as_object_mut()
        .unwrap()
        .remove("is_topic_message");
    selected["message"]
        .as_object_mut()
        .unwrap()
        .remove("message_thread_id");
    let (url, calls) = server(vec![
        (
            200,
            "",
            json!({"ok":true,"result":selected["message"]}).to_string(),
        ),
        (
            200,
            "",
            json!({"ok":true,"result":[{"update_id":19,"callback_query":selected}]}).to_string(),
        ),
    ]);
    let mut bot = Telegram::new("1:fixture").unwrap();
    bot.origin = url;
    let to = bot.message(10, &json!({
        "chat":{"id":-10055},"from":{"id":81,"is_bot":false},"message_id":45,"text":"/reasoning"
    })).unwrap().unwrap();
    let rules = [AccessRule {
        context: ContextScope::Main,
        ..grant()
    }];
    let policy = AccessPolicy::new(&rules);
    let pending = bot
        .post_choice_menu(&to, "Choose", &CHOICES, &policy)
        .await
        .unwrap();
    let post = calls.recv().unwrap();
    assert!(post.body.get("message_thread_id").is_none());
    assert_eq!(post.body["reply_parameters"]["message_id"], 45);
    let batch = bot.poll_interactive(None, 0, false).await.unwrap();
    assert_eq!(
        calls.recv().unwrap().body["allowed_updates"],
        json!(["message", "callback_query"])
    );
    assert_eq!(batch.next_offset, Some(20));
    let [TelegramInteractiveEvent::Choice(selection)] = batch.events.as_slice() else {
        panic!("expected one choice and no reactions");
    };
    assert_eq!(pending.admit(selection, &policy), Ok("low"));
}
