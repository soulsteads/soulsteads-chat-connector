//! Narrow Teams Adaptive Card controls and approval reactions.
//!
//! The host must authenticate the Bot Connector before calling admit_*.
//! Correlation IDs are shown to clients, so they are not authentication
//! secrets. Bind them to provider-issued prompt receipts, and enforce expiry
//! and an atomic one-use decision in the host before doing anything.
use serde_json::{Value, json};

const SCHEMA: &str = "http://adaptivecards.io/schemas/adaptive-card.json";
const ATTACHMENT: &str = "application/vnd.microsoft.card.adaptive";
const ACTION_TAG: &str = "soulsteads.choice";
const CHOICE_INPUT: &str = "soulsteadsChoice";
const CHECK: &str = "2705_whiteheavycheckmark";
const CROSS: &str = "274c_crossmark";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TeamsControlDecision {
    Approve,
    Deny,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TeamsControlSelection<'a> {
    Choice(&'a str),
    Approval(TeamsControlDecision),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TeamsControlInteraction {
    Command,
    Approval,
}

#[derive(Clone, Copy)]
pub(crate) struct TeamsCardChoice<'a> {
    pub(crate) id: &'a str,
    pub(crate) label: &'a str,
}

#[derive(Clone, Copy)]
pub(crate) enum TeamsCardMenu<'a> {
    StaticChoices(&'a [TeamsCardChoice<'a>]),
    Approval,
}

fn label(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
fn ascii_id(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn correlation(value: &str) -> bool {
    // A host-generated unique correlation ID, not an authentication token.
    value.len() >= 16 && ascii_id(value, 128)
}

fn checked_ids(choices: &[TeamsCardChoice<'_>]) -> bool {
    (1..=20).contains(&choices.len())
        && choices.iter().enumerate().all(|(i, c)| {
            ascii_id(c.id, 48) && label(c.label, 100) && !choices[..i].iter().any(|p| p.id == c.id)
        })
}

/// Build the Teams Bot Framework attachment, using Action.Submit and schema
/// 1.3. Hosts choose when to send it and retain the returned Teams activity ID.
/// Do not embed credentials, policy, or authoritative action inputs here.
pub(crate) fn teams_card_attachment(
    title: &str,
    correlation_id: &str,
    menu: TeamsCardMenu<'_>,
) -> Option<Value> {
    if !label(title, 400) || !correlation(correlation_id) {
        return None;
    }
    let mut body = vec![json!({"type":"TextBlock","text":title,"wrap":true})];
    let actions = match menu {
        TeamsCardMenu::StaticChoices(choices) if checked_ids(choices) => {
            body.push(json!({"type":"Input.ChoiceSet","id":CHOICE_INPUT,"label":"Choose an option",
                "style":"compact","isMultiSelect":false,"isRequired":true,
                "choices":choices.iter().map(|c|json!({"title":c.label,"value":c.id})).collect::<Vec<_>>()}));
            vec![
                json!({"type":"Action.Submit","title":"Submit","data":{"soulsteadsAction":ACTION_TAG,"soulsteadsPrompt":correlation_id}}),
            ]
        }
        TeamsCardMenu::StaticChoices(_) => return None,
        TeamsCardMenu::Approval => vec![
            json!({"type":"Action.Submit","title":"Approve","style":"positive","data":{"soulsteadsAction":ACTION_TAG,"soulsteadsPrompt":correlation_id,(CHOICE_INPUT):"approve"}}),
            json!({"type":"Action.Submit","title":"Deny","style":"destructive","data":{"soulsteadsAction":ACTION_TAG,"soulsteadsPrompt":correlation_id,(CHOICE_INPUT):"deny"}}),
        ],
    };
    Some(
        json!({"contentType":ATTACHMENT,"content":{"$schema":SCHEMA,"type":"AdaptiveCard",
        "version":"1.3","body":body,"actions":actions}}),
    )
}

/// Store only after a successful authenticated Bot Connector send. Actor is
/// the exact intended human user from the installation. Thread is derived
/// from the original admitted conversation, never from card form data.
pub(crate) struct TeamsPendingControl<'a> {
    pub(crate) bot: &'a str,
    pub(crate) tenant: &'a str,
    pub(crate) conversation: &'a str,
    pub(crate) thread: Option<&'a str>,
    pub(crate) actor: &'a str,
    pub(crate) provider_prompt: &'a str,
    pub(crate) correlation: &'a str,
    pub(crate) menu: TeamsCardMenu<'a>,
}

fn context_matches(event: &Value, p: &TeamsPendingControl<'_>) -> bool {
    fn opaque(v: &str) -> bool {
        !v.is_empty() && v.len() <= 512 && !v.chars().any(char::is_control)
    }
    let t1 = &event["conversation"]["tenantId"];
    let t2 = &event["channelData"]["tenant"]["id"];
    [p.bot, p.tenant, p.conversation, p.actor, p.provider_prompt]
        .into_iter()
        .all(opaque)
        && p.thread.is_none_or(opaque)
        && p.bot != p.actor
        && event["channelId"] == "msteams"
        && event["recipient"]["id"] == p.bot
        && event["conversation"]["id"] == p.conversation
        && (!t1.is_null() || !t2.is_null())
        && (t1.is_null() || t1 == p.tenant)
        && (t2.is_null() || t2 == p.tenant)
        && event["from"]["id"] == p.actor
        && matches!(event["from"]["role"].as_str(), None | Some("user"))
        && event["replyToId"] == p.provider_prompt
}

type TeamsPolicy<'a> = &'a dyn Fn(TeamsControlInteraction, &TeamsPendingControl<'_>) -> bool;

/// Authenticate outside this helper. Exact card receipt, actor, bot, tenant,
/// conversation, and current policy all must match. This admits a typed
/// selection only; it never performs the action.
pub(crate) fn admit_teams_card<'a>(
    event: &Value,
    pending: &TeamsPendingControl<'a>,
    policy: TeamsPolicy<'_>,
) -> Option<TeamsControlSelection<'a>> {
    if !context_matches(event, pending) || !correlation(pending.correlation) {
        return None;
    }
    let data = if event["type"] == "message" {
        &event["value"]
    } else if event["type"] == "invoke"
        && event["name"] == "adaptiveCard/action"
        && event["value"]["action"]["type"] == "Action.Execute"
        && event["value"]["action"]["verb"] == ACTION_TAG
    {
        &event["value"]["action"]["data"]
    } else {
        return None;
    };
    if data["soulsteadsAction"] != ACTION_TAG || data["soulsteadsPrompt"] != pending.correlation {
        return None;
    }
    let selected = data[CHOICE_INPUT].as_str()?;
    match pending.menu {
        TeamsCardMenu::Approval if policy(TeamsControlInteraction::Approval, pending) => {
            Some(TeamsControlSelection::Approval(match selected {
                "approve" => TeamsControlDecision::Approve,
                "deny" => TeamsControlDecision::Deny,
                _ => return None,
            }))
        }
        TeamsCardMenu::StaticChoices(choices)
            if checked_ids(choices) && policy(TeamsControlInteraction::Command, pending) =>
        {
            choices
                .iter()
                .find(|c| c.id == selected)
                .map(|c| TeamsControlSelection::Choice(c.id))
        }
        _ => None,
    }
}

/// Only a single recognized addition can be an approval. Removed reactions,
/// multiple/ambiguous additions, ordinary unrelated emoji, and unsolicited
/// targets are ignored. A host must atomically consume across card/reaction
/// inputs for this same pending approval.
pub(crate) fn admit_teams_approval_reaction(
    event: &Value,
    pending: &TeamsPendingControl<'_>,
    policy: TeamsPolicy<'_>,
) -> Option<TeamsControlDecision> {
    if !matches!(pending.menu, TeamsCardMenu::Approval)
        || !context_matches(event, pending)
        || event["type"] != "messageReaction"
        || !(event["reactionsRemoved"].is_null()
            || event["reactionsRemoved"]
                .as_array()
                .is_some_and(Vec::is_empty))
    {
        return None;
    }
    let [choice] = event["reactionsAdded"].as_array()?.as_slice() else {
        return None;
    };
    let result = match choice["type"].as_str()? {
        CHECK => TeamsControlDecision::Approve,
        CROSS => TeamsControlDecision::Deny,
        _ => return None,
    };
    policy(TeamsControlInteraction::Approval, pending).then_some(result)
}

#[cfg(test)]
#[path = "../../tests/unit/teams/controls.rs"]
mod tests;
