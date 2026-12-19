use super::*;

const ID: &str = "fixtureprompt12345";
const OPTIONS: &[TeamsCardChoice<'static>] = &[TeamsCardChoice {
    id: "blue",
    label: "Blue",
}];
fn pending(menu: TeamsCardMenu<'static>) -> TeamsPendingControl<'static> {
    TeamsPendingControl {
        bot: "28:bot",
        actor: "29:original-human",
        tenant: "fixture-tenant",
        conversation: "19:fixture@thread.tacv2",
        thread: Some("thread-root"),
        provider_prompt: "provider-issued-card",
        correlation: ID,
        menu,
    }
}
fn base() -> Value {
    json!({"type":"message","channelId":"msteams","recipient":{"id":"28:bot"},
        "conversation":{"id":"19:fixture@thread.tacv2","tenantId":"fixture-tenant"},
        "channelData":{"tenant":{"id":"fixture-tenant"}},"from":{"id":"29:original-human","role":"user"},
        "replyToId":"provider-issued-card"})
}
fn approval(op: TeamsControlInteraction, p: &TeamsPendingControl<'_>) -> bool {
    op == TeamsControlInteraction::Approval && p.thread == Some("thread-root")
}
fn value(choice: &str) -> Value {
    json!({"soulsteadsAction":ACTION_TAG,"soulsteadsPrompt":ID,(CHOICE_INPUT):choice})
}

#[test]
fn emits_playground_shape_and_no_authoritative_secrets() {
    let m = teams_card_attachment("Choose", ID, TeamsCardMenu::StaticChoices(OPTIONS)).unwrap();
    assert_eq!(m["contentType"], ATTACHMENT);
    assert_eq!(m["content"]["version"], "1.3");
    assert_eq!(
        m["content"]["body"][1]["choices"],
        json!([{"title":"Blue","value":"blue"}])
    );
    assert_eq!(m["content"]["actions"][0]["type"], "Action.Submit");
    assert_eq!(
        m["content"]["actions"][0]["data"],
        json!({"soulsteadsAction":ACTION_TAG,"soulsteadsPrompt":ID})
    );
    let a =
        teams_card_attachment("Approve this exact action?", ID, TeamsCardMenu::Approval).unwrap();
    assert_eq!(a["content"]["actions"][0]["data"][CHOICE_INPUT], "approve");
    assert_eq!(a["content"]["actions"][1]["data"][CHOICE_INPUT], "deny");
    assert!(
        teams_card_attachment("Choose", ID, TeamsCardMenu::StaticChoices(&[OPTIONS[0]; 2]))
            .is_none()
    );
}

#[test]
fn exact_submit_invoke_and_approval_policy() {
    let mut message = base();
    message["value"] = value("approve");
    let p = pending(TeamsCardMenu::Approval);
    assert_eq!(
        admit_teams_card(&message, &p, &approval),
        Some(TeamsControlSelection::Approval(
            TeamsControlDecision::Approve
        ))
    );
    assert_eq!(admit_teams_card(&message, &p, &|_, _| false), None);
    let mut invoke = message.clone();
    invoke["type"] = json!("invoke");
    invoke["name"] = json!("adaptiveCard/action");
    invoke["value"] =
        json!({"action":{"type":"Action.Execute","verb":ACTION_TAG,"data":value("deny")}});
    assert_eq!(
        admit_teams_card(&invoke, &p, &approval),
        Some(TeamsControlSelection::Approval(TeamsControlDecision::Deny))
    );
    for (path, to) in [
        ("/replyToId", "different-post"),
        ("/from/id", "other"),
        ("/from/role", "bot"),
        ("/channelData/tenant/id", "other-tenant"),
        ("/conversation/id", "other-chat"),
        ("/recipient/id", "other-bot"),
        ("/value/soulsteadsPrompt", "alternate-identifier"),
        ("/value/soulsteadsChoice", "other"),
    ] {
        let mut wrong = message.clone();
        *wrong.pointer_mut(path).unwrap() = json!(to);
        assert_eq!(admit_teams_card(&wrong, &p, &approval), None, "{path}");
    }
    let generic = pending(TeamsCardMenu::StaticChoices(OPTIONS));
    message["value"] = value("blue");
    assert_eq!(
        admit_teams_card(&message, &generic, &|op, _| op
            == TeamsControlInteraction::Command),
        Some(TeamsControlSelection::Choice("blue"))
    );
    assert_eq!(admit_teams_card(&message, &generic, &approval), None);
}

#[test]
fn exact_single_reaction_uses_only_current_approval_grant() {
    let mut reaction = base();
    reaction["type"] = json!("messageReaction");
    let p = pending(TeamsCardMenu::Approval);
    reaction["reactionsAdded"] = json!([{"type":CHECK}]);
    assert_eq!(
        admit_teams_approval_reaction(&reaction, &p, &approval),
        Some(TeamsControlDecision::Approve)
    );
    assert_eq!(
        admit_teams_approval_reaction(&reaction, &p, &|_, _| false),
        None
    );
    reaction["reactionsAdded"] = json!([{"type":CROSS}]);
    assert_eq!(
        admit_teams_approval_reaction(&reaction, &p, &approval),
        Some(TeamsControlDecision::Deny)
    );
    for replies in [
        json!([]),
        json!([{"type":"like"}]),
        json!([{"type":CHECK},{"type":CROSS}]),
    ] {
        reaction["reactionsAdded"] = replies;
        assert_eq!(
            admit_teams_approval_reaction(&reaction, &p, &approval),
            None
        );
    }
    reaction["reactionsAdded"] = json!([{"type":CHECK}]);
    reaction["reactionsRemoved"] = json!([{"type":CROSS}]);
    assert_eq!(
        admit_teams_approval_reaction(&reaction, &p, &approval),
        None
    );
    reaction["reactionsRemoved"] = json!([]);
    reaction["replyToId"] = Value::Null;
    assert_eq!(
        admit_teams_approval_reaction(&reaction, &p, &approval),
        None
    );
}
