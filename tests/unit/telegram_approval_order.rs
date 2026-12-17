use super::*;
use crate::test_support::server;
use serde_json::json;

#[tokio::test]
async fn approval_poll_exposes_messages_and_reactions_in_numeric_update_order() {
    let poll = json!({"ok":true,"result":[
        {"update_id":10,"message":{
            "from":{"id":81,"is_bot":false},"chat":{"id":-10055},
            "message_id":42,"text":"/reasoning reset"
        }},
        {"update_id":9,"message_reaction":{
            "chat":{"id":-10055},"message_id":385,"user":{"id":81,"is_bot":false},
            "date":1712345678,"old_reaction":[],"new_reaction":[{"type":"emoji","emoji":"👍"}]
        }},
        {"update_id":11,"message_reaction_count":{}}
    ]});
    let (url, calls) = server(vec![(200, "", poll.to_string())]);
    let mut bot = Telegram::new("1:fixture").unwrap();
    bot.origin = url;
    let batch = bot.poll_with_approval_reactions(Some(9), 0).await.unwrap();
    assert_eq!(batch.next_offset, Some(12));
    assert_eq!(batch.messages.len(), 1);
    assert_eq!(batch.reactions.len(), 1);
    assert!(matches!(
        batch.ordered_events().unwrap().as_slice(),
        [(9, TelegramApprovalEvent::Reaction(reaction)), (10, TelegramApprovalEvent::Message(message))]
            if reaction.update_id() == 9 && message.text() == "/reasoning reset"
    ));
    let call = calls.recv().unwrap();
    assert!(call.request.contains("/getUpdates "));
    assert_eq!(call.body["offset"], 9);
    assert_eq!(
        call.body["allowed_updates"],
        json!(["message", "message_reaction"])
    );
    assert!(calls.try_recv().is_err());
}
