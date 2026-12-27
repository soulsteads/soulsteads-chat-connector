use super::*;
use crate::{
    access::{AccessRule, ContextScope, SenderScope},
    test_support::server,
    whatsapp::verifier,
};
use hmac::Mac;
use serde_json::{Value, json};

fn payload(account: &str, phone: &str, messages: Vec<Value>) -> String {
    json!({"object":"whatsapp_business_account","entry":[{"id": account,"changes":[{
        "field":"messages","value":{"messaging_product":"whatsapp",
        "metadata":{"phone_number_id":phone},"messages":messages}
    }]}]})
    .to_string()
}

fn sign(body: &str) -> String {
    let mut hmac = verifier("app-secret");
    hmac.update(body.as_bytes());
    format!("sha256={:x}", hmac.finalize().into_bytes())
}

#[tokio::test]
async fn authenticates_scoped_reaction_candidates_and_discards_batch_conflicts() {
    let (url, requests) = server(vec![(
        200,
        "",
        r#"{"messages":[{"id":"wamid.prompt"}]}"#.into(),
    )]);
    let bot = |phone| WhatsApp::new("fixture", "app-secret", "verify", "1234", phone).unwrap();
    let mut connector = bot("5678");
    connector.origin = url;
    let body = payload(
        "1234",
        "5678",
        vec![json!({"id":"wamid.request","from":"15125550100",
        "type":"text","text":{"body":"Please ask for approval"}})],
    );
    let original = &connector.events(&sign(&body), body.as_bytes()).unwrap()[0];
    let grant = AccessRule {
        provider: crate::Provider::WhatsApp,
        conversation: "15125550100",
        sender: SenderScope::Exact("15125550100"),
        context: ContextScope::Main,
        interaction: Interaction::Approval,
    };
    let approval_rules = [grant];
    let approval = AccessPolicy::new(&approval_rules);
    let command_rules = [AccessRule {
        interaction: Interaction::Command,
        ..grant
    }];
    let command = AccessPolicy::new(&command_rules);
    assert!(matches!(
        connector
            .reply_with_approval_reactions(original, "Pending", &command)
            .await,
        Err(Error::Authentication)
    ));
    assert!(requests.try_recv().is_err());
    let menu = connector
        .reply_with_approval_reactions(original, "Pending", &approval)
        .await
        .unwrap();
    assert_eq!(menu.prompt_event_id(), "wamid.prompt");
    let req = requests.recv().unwrap();
    assert!(req.request.starts_with("POST /5678/messages "));
    assert_eq!(
        req.body,
        json!({
            "messaging_product":"whatsapp","recipient_type":"individual",
            "to":"15125550100","context":{"message_id":"wamid.request"},"type":"text",
            "text":{"body":"Pending\n\nReact with ✅ to approve or ❌ to deny.","preview_url":false}
        })
    );
    let reaction = |id, actor, target, emoji| json!({"id":id,"from":actor,"type":"reaction","reaction":{"message_id":target,"emoji":emoji}});
    let yes = reaction("wamid.yes", "15125550100", "wamid.prompt", "✅");
    let no = reaction("wamid.no", "15125550100", "wamid.prompt", "❌");
    let body = payload(
        "1234",
        "5678",
        vec![
            yes.clone(),
            yes.clone(),
            reaction("wamid.other", "15125550101", "wamid.prompt", "❌"),
            reaction("wamid.wrong", "15125550100", "wamid.other", "❌"),
            json!({"id":"wamid.removed","from":"15125550100","type":"reaction","reaction":{"message_id":"wamid.prompt"}}),
            reaction("wamid.unknown", "15125550100", "wamid.prompt", "💯"),
            json!({"id":"wamid.button","from":"15125550100","type":"interactive",
            "context":{"id":"wamid.prompt"},"interactive":{"type":"button_reply","button_reply":{"id":"approve"}}}),
        ],
    );
    assert!(matches!(
        connector.approval_reactions("sha256=x", body.as_bytes(), &menu, &approval),
        Err(Error::Authentication)
    ));
    assert!(matches!(
        bot("9999").approval_reactions(&sign(&body), body.as_bytes(), &menu, &approval),
        Err(Error::WrongDestination)
    ));
    assert!(
        connector
            .approval_reactions(&sign(&body), body.as_bytes(), &menu, &command)
            .unwrap()
            .is_empty()
    );
    assert!(
        connector
            .events(&sign(&body), body.as_bytes())
            .unwrap()
            .is_empty()
    );
    let actual = connector
        .approval_reactions(&sign(&body), body.as_bytes(), &menu, &approval)
        .unwrap();
    assert_eq!(actual.len(), 1);
    assert_eq!(actual[0].event_id(), "wamid.yes");
    assert_eq!(actual[0].original_message().event_id(), "wamid.request");
    assert_eq!(actual[0].prompt_event_id(), "wamid.prompt");
    assert_eq!(
        actual[0].authorized_decision(&approval),
        Some(WhatsAppApprovalDecision::Approve)
    );
    assert_eq!(actual[0].authorized_decision(&command), None);
    for (account, phone, events) in [
        ("1234", "5678", vec![yes.clone(), no.clone()]),
        ("9999", "5678", vec![yes.clone()]),
        ("1234", "9999", vec![yes]),
    ] {
        let body = payload(account, phone, events);
        assert!(
            connector
                .approval_reactions(&sign(&body), body.as_bytes(), &menu, &approval)
                .unwrap()
                .is_empty()
        );
    }
    let body = payload("1234", "5678", vec![no]);
    let denied = connector
        .approval_reactions(&sign(&body), body.as_bytes(), &menu, &approval)
        .unwrap();
    assert_eq!(
        denied[0].authorized_decision(&approval),
        Some(WhatsAppApprovalDecision::Deny)
    );
    assert!(requests.try_recv().is_err());
}
