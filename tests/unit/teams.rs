use super::*;
use crate::{
    Chat,
    access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
    test_support::server,
};
const TENANT: &str = "00000000-0000-0000-0000-000000000001";
const BOT: &str = "test-bot";
const USER: &str = "user-id-0";
fn activity(url: &str) -> Value {
    json!({
        "id":"request-1","type":"message","channelId":"msteams","serviceUrl":url,
        "recipient":{"id":BOT},"from":{"id":USER,"role":"user"},
        "conversation":{"id":"fixture-chat","conversationType":"personal","tenantId":TENANT},
        "channelData":{"tenant":{"id":TENANT}},
        "text":"Hi there",
    })
}

#[tokio::test]
async fn teams_local_posts_and_admits_only_the_exact_native_prompt() {
    let (origin, calls) = server(vec![
        (201, "", json!({"id":"reply-1"}).to_string()),
        (201, "", json!({"id":"prompt-1"}).to_string()),
    ]);
    let url = format!("{origin}/_connector");
    let teams = Teams::playground(&url, BOT, TENANT).unwrap();
    let value = activity(&url);
    let message = teams
        .ingest_playground(&serde_json::to_vec(&value).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(message.context(), ChatContext::Main);
    assert_eq!(
        teams.indicate_typing(&message).await,
        Ok(TypingOutcome::Unsupported)
    );
    assert_eq!(
        teams
            .respond_in_context(&message, "**Hello**")
            .await
            .unwrap()
            .message_id,
        "reply-1"
    );
    let posted = calls.recv().unwrap();
    assert!(
        posted
            .request
            .starts_with("POST /_connector/v3/conversations/fixture-chat/activities ")
    );
    assert_eq!(posted.body["text"], "**Hello**");
    assert!(posted.body.get("replyToId").is_none());

    let rules = [AccessRule {
        provider: Provider::Teams,
        conversation: "fixture-chat",
        context: ContextScope::Main,
        sender: SenderScope::Exact(USER),
        interaction: Interaction::Approval,
    }];
    let policy = AccessPolicy::new(&rules);
    let pending = teams
        .post_control(
            &message,
            "Approve text fixture?",
            "fixture-123456789",
            TeamsMenu::Approval,
            &policy,
        )
        .await
        .unwrap();
    let posted = calls.recv().unwrap();
    assert_eq!(
        posted.body["attachments"][0]["contentType"],
        "application/vnd.microsoft.card.adaptive"
    );
    assert_eq!(pending.prompt_id(), "prompt-1");
    let mut callback = value;
    callback["id"] = json!("callback-1");
    callback["text"] = Value::Null;
    callback["replyToId"] = json!("prompt-1");
    callback["value"] = posted.body["attachments"][0]["content"]["actions"][0]["data"].clone();
    let submit = |event: &Value, policy: &AccessPolicy<'_>| {
        teams.admit_playground_control(&serde_json::to_vec(event).unwrap(), &pending, policy)
    };
    assert_eq!(
        submit(&callback, &policy),
        Ok(Some(TeamsSelection::Approve))
    );
    assert_eq!(submit(&callback, &AccessPolicy::new(&[])), Ok(None));
    let mut wrong = callback.clone();
    wrong["from"]["id"] = json!("other-actor");
    assert_eq!(submit(&wrong, &policy), Ok(None));
    wrong = callback.clone();
    wrong["replyToId"] = json!("other-prompt");
    assert_eq!(submit(&wrong, &policy), Ok(None));
    let mut reacted = callback;
    reacted["type"] = json!("messageReaction");
    reacted["reactionsAdded"] = json!([{"type":"274c_crossmark"}]);
    assert_eq!(submit(&reacted, &policy), Ok(Some(TeamsSelection::Deny)));
    reacted["reactionsRemoved"] = json!([{"type":"2705_whiteheavycheckmark"}]);
    assert_eq!(submit(&reacted, &policy), Ok(None));
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn teams_accepted_without_id_never_produces_a_receipt_or_retries() {
    let (url, calls) = server(vec![(202, "", "".to_owned())]);
    let teams = Teams::playground(&url, BOT, TENANT).unwrap();
    let message = teams
        .ingest_playground(&serde_json::to_vec(&activity(&url)).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        teams.reply(&message, "Potentially accepted").await,
        Err(Error::Payload)
    );
    assert!(
        calls
            .recv()
            .unwrap()
            .request
            .starts_with("POST /v3/conversations/fixture-chat/activities ")
    );
    assert!(calls.try_recv().is_err());
}

#[test]
fn teams_host_supplies_and_refreshes_credentials_without_replacing_the_connector() {
    let connector = Teams::new(
        "https://smba.trafficmanager.net/teams/",
        BOT,
        "app-id",
        TENANT,
        "initial.token",
    )
    .unwrap();
    let binding = connector.binding.clone();
    connector.set_connector_token("next.token").unwrap();
    assert!(Arc::ptr_eq(&binding, &connector.binding));
    assert_eq!(
        connector.set_connector_token("contains whitespace"),
        Err(Error::Configuration)
    );
    let value = connector.bearer.as_ref().unwrap().read().unwrap();
    assert_eq!(value.to_str().unwrap(), "Bearer next.token");
    assert!(value.is_sensitive());
}

#[test]
fn teams_refuses_mismatched_and_targeted_payloads_and_keeps_modern_root() {
    let url = "http://127.0.0.1:29292/_connector";
    let teams = Teams::playground(url, BOT, TENANT).unwrap();
    assert!(Teams::playground("http://192.0.2.4:90", BOT, TENANT).is_err());
    let mut a = activity(url);
    a["serviceUrl"] = json!("https://different.example");
    assert!(matches!(
        teams.ingest_playground(&serde_json::to_vec(&a).unwrap()),
        Err(Error::WrongDestination)
    ));
    a = activity(url);
    a["recipient"]["isTargeted"] = json!(true);
    assert!(
        teams
            .ingest_playground(&serde_json::to_vec(&a).unwrap())
            .unwrap()
            .is_none()
    );
    a = activity(url);
    a["conversation"]["conversationType"] = json!("channel");
    a["channelData"]["channel"]["id"] = json!("original-channel");
    assert!(matches!(
        teams.normalize_activity(a.clone(), false),
        Err(Error::Unsupported)
    ));
    a["channelData"]["replyChain"]["id"] = json!("exact-root");
    let event = teams.normalize_activity(a, false).unwrap().unwrap();
    assert_eq!(event.conversation_id(), "original-channel");
    assert_eq!(event.context(), ChatContext::Thread("exact-root"));
}

#[tokio::test]
async fn sends_a_modern_reply_to_the_exact_chain_path_without_starting_a_new_thread() {
    use crate::{Chat, test_support::server};
    let (origin, calls) = server(vec![(201, "", json!({"id":"reply-42"}).to_string())]);
    let origin = format!("{origin}/_connector");
    let teams = Teams::playground(&origin, "bot", "tenant").unwrap();
    // Run the production route algorithm against a local, account-free wire fixture.
    let activity = json!({
        "id":"msg-1","type":"message","channelId":"msteams","serviceUrl":origin,
        "recipient":{"id":"bot"},"from":{"id":"actor","role":"user"},
        "conversation":{"id":"source-conversation","conversationType":"channel","tenantId":"tenant"},
        "channelData":{"tenant":{"id":"tenant"},"channel":{"id":"source-channel"},"replyChain":{"id":"original-root"}},
        "text":"hello"
    });
    let event = teams
        .normalize_activity(
            teams
                .parse(&serde_json::to_vec(&activity).unwrap())
                .unwrap(),
            false,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        teams
            .respond_in_context(&event, "Good morning")
            .await
            .unwrap()
            .message_id,
        "reply-42"
    );
    let call = calls.recv().unwrap();
    assert!(call.request.starts_with(
        "POST /_connector/v3/conversations/source-channel/replyChains/original-root "
    ));
    assert_eq!(call.body["conversation"]["id"], "source-channel");
    assert!(call.body.get("replyToId").is_none());
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn main_channel_message_still_replies_on_original_chain() {
    let (origin, calls) = server(vec![
        (201, "", json!({"id":"reply-1"}).to_string()),
        (201, "", json!({"id":"prompt-1"}).to_string()),
    ]);
    let teams = Teams::playground(&origin, BOT, TENANT).unwrap();
    let mut incoming = activity(&origin);
    incoming["conversation"]["conversationType"] = json!("channel");
    incoming["conversation"]["id"] = json!("wire-conversation");
    incoming["channelData"]["channel"]["id"] = json!("source-channel");
    incoming["channelData"]["replyChain"]["id"] = json!("request-1");
    let event = teams
        .normalize_activity(incoming.clone(), false)
        .unwrap()
        .unwrap();
    assert_eq!(event.context(), ChatContext::Main);
    let exact_path = "POST /v3/conversations/source-channel/replyChains/request-1 ";
    assert_eq!(
        teams.reply(&event, "reply").await.unwrap().message_id,
        "reply-1"
    );
    assert!(calls.recv().unwrap().request.starts_with(exact_path));

    let rules = [AccessRule {
        provider: Provider::Teams,
        conversation: "source-channel",
        context: ContextScope::Main,
        sender: SenderScope::Exact(USER),
        interaction: Interaction::Approval,
    }];
    let policy = AccessPolicy::new(&rules);
    let pending = teams
        .post_control(
            &event,
            "Approve?",
            "fixture-123456789",
            TeamsMenu::Approval,
            &policy,
        )
        .await
        .unwrap();
    let sent = calls.recv().unwrap();
    assert!(sent.request.starts_with(exact_path));
    let mut callback = incoming;
    callback["conversation"]["id"] = json!("source-channel");
    callback["id"] = json!("callback-1");
    callback["replyToId"] = json!(pending.prompt_id());
    callback["value"] = sent.body["attachments"][0]["content"]["actions"][0]["data"].clone();
    let submit = |callback: &Value| {
        teams.admit_playground_control(&serde_json::to_vec(callback).unwrap(), &pending, &policy)
    };
    assert_eq!(submit(&callback), Ok(Some(TeamsSelection::Approve)));
    callback["channelData"]["replyChain"]["id"] = json!("different-root");
    assert_eq!(submit(&callback), Ok(None));
    assert!(calls.try_recv().is_err());
}
