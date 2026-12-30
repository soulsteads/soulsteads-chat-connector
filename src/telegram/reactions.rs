//! Explicitly enabled Telegram approval reactions; never executes an action.
use super::{
    Telegram,
    choices::{TelegramInteractiveBatch, TelegramInteractiveEvent, parse_callback},
};
use crate::{
    ChatContext, Error, Message, Provider,
    access::{AccessPolicy, Interaction},
};
use serde_json::Value;
use std::collections::BTreeSet;

/// Telegram's standard positive/negative reactions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TelegramApprovalDecision {
    Approve,
    Deny,
}

/// One authenticated poll batch; use a single poller per bot.
pub struct TelegramApprovalBatch {
    pub messages: Vec<Message>,
    pub reactions: Vec<TelegramApprovalReaction>,
    /// Persist only after processing all events. Save the consumed approval
    /// and the application decision atomically; this is not a one-use guard.
    pub next_offset: Option<i64>,
}

/// An ordinary message or an individual approval reaction in an approval poll.
#[non_exhaustive]
pub enum TelegramApprovalEvent<'a> {
    Message(&'a Message),
    Reaction(&'a TelegramApprovalReaction),
}

impl TelegramApprovalBatch {
    /// Read both streams together, in numeric Telegram update-ID order.
    /// Iterate this view before saving `next_offset` when processing text
    /// commands and approval reactions in the same poll. An altered batch
    /// containing a non-Telegram message or invalid event ID returns an error.
    pub fn ordered_events(&self) -> Result<Vec<(i64, TelegramApprovalEvent<'_>)>, Error> {
        let mut ordered = Vec::with_capacity(self.messages.len() + self.reactions.len());
        for message in &self.messages {
            if message.provider() != Provider::Telegram {
                return Err(Error::WrongDestination);
            }
            let update_id = message
                .event_id()
                .parse::<i64>()
                .ok()
                .filter(|id| *id >= 0)
                .ok_or(Error::Payload)?;
            ordered.push((update_id, TelegramApprovalEvent::Message(message)));
        }
        ordered.extend(self.reactions.iter().map(|reaction| {
            (
                reaction.update_id(),
                TelegramApprovalEvent::Reaction(reaction),
            )
        }));
        ordered.sort_by_key(|(id, _)| *id);
        Ok(ordered)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/telegram_approval_order.rs"]
mod ordered_tests;

/// An event produced only by the configured bot's authenticated poll.
pub struct TelegramApprovalReaction {
    bot: String,
    chat: i64,
    message: i64,
    actor: i64,
    update_id: i64,
    occurred_at_unix: i64,
    decision: TelegramApprovalDecision,
}

impl TelegramApprovalReaction {
    pub fn update_id(&self) -> i64 {
        self.update_id
    }
    pub fn occurred_at_unix(&self) -> i64 {
        self.occurred_at_unix
    }
    /// Index pending approvals by installation, conversation, and prompt.
    pub fn source(&self) -> (i64, i64) {
        (self.chat, self.message)
    }
}

/// An individual, unambiguous approval reaction received by a host-owned Bot
/// API poll. These are provider facts, not an authorization decision. Hosts
/// must bind them to a confirmed pending prompt and consume it exactly once.
#[derive(Debug)]
pub struct BotApprovalReaction {
    chat: i64,
    message: i64,
    actor: i64,
    update_id: i64,
    occurred_at_unix: i64,
    group: bool,
    decision: TelegramApprovalDecision,
}

impl BotApprovalReaction {
    pub fn source(&self) -> (i64, i64) {
        (self.chat, self.message)
    }
    pub fn actor_id(&self) -> i64 {
        self.actor
    }
    pub fn update_id(&self) -> i64 {
        self.update_id
    }
    pub fn occurred_at_unix(&self) -> i64 {
        self.occurred_at_unix
    }
    pub fn is_group(&self) -> bool {
        self.group
    }
    pub fn decision(&self) -> TelegramApprovalDecision {
        self.decision
    }
}

pub(super) fn parse_host_reaction(update_id: i64, value: &Value) -> Option<BotApprovalReaction> {
    let reaction = parse_reaction(update_id, value)?;
    // The shared parser bounds the arrays and compares their contents. On the
    // host wire, also require a known shape for every retained or added entry.
    if !["old_reaction", "new_reaction"].into_iter().all(|key| {
        value[key]
            .as_array()
            .is_some_and(|entries| entries.iter().all(is_well_formed_host_reaction_type))
    }) {
        return None;
    }
    let group = match value["chat"]["type"].as_str()? {
        "group" | "supergroup" if reaction.chat < 0 => true,
        "private" if reaction.chat == reaction.actor => false,
        _ => return None,
    };
    Some(BotApprovalReaction {
        chat: reaction.chat,
        message: reaction.message,
        actor: reaction.actor,
        update_id: reaction.update_id,
        occurred_at_unix: reaction.occurred_at_unix,
        group,
        decision: reaction.decision,
    })
}

fn is_well_formed_host_reaction_type(value: &Value) -> bool {
    let Some(fields) = value.as_object() else {
        return false;
    };
    let payload = match value["type"].as_str() {
        Some("emoji") => "emoji",
        Some("custom_emoji") => "custom_emoji_id",
        Some("paid") => return fields.len() == 1,
        _ => return false,
    };
    fields.len() == 2 && value[payload].as_str().is_some_and(|text| !text.is_empty())
}

/// A provider-issued approval prompt bound to the original actor and topic.
/// The host must retain the pending action, check expiry, and atomically
/// consume it exactly once before applying any admitted decision.
pub struct TelegramPendingReactionApproval {
    bot: String,
    chat: i64,
    message: i64,
    actor: i64,
    topic: Option<String>,
}

impl TelegramPendingReactionApproval {
    pub fn source(&self) -> (i64, i64) {
        (self.chat, self.message)
    }

    /// Applies the *current* approval policy. A successful match is only a
    /// typed input, not authorization to bypass host expiry or one-use checks.
    pub fn admit(
        &self,
        reaction: &TelegramApprovalReaction,
        policy: &AccessPolicy<'_>,
    ) -> Result<TelegramApprovalDecision, Error> {
        let context = self
            .topic
            .as_deref()
            .map_or(ChatContext::Main, ChatContext::Thread);
        if reaction.bot != self.bot
            || reaction.source() != self.source()
            || reaction.actor != self.actor
            || !policy.matches(
                Provider::Telegram,
                &self.chat.to_string(),
                context,
                &self.actor.to_string(),
                Interaction::Approval,
            )
        {
            return Err(Error::WrongDestination);
        }
        Ok(reaction.decision)
    }
}

impl Telegram {
    /// Publish a host-authored, action-specific prompt. Explain that 👍
    /// approves and 👎 denies. This does not change chat settings or add a
    /// reaction. Do not fall back to general channel approval when unavailable.
    pub async fn post_reaction_approval(
        &self,
        to: &Message,
        text: &str,
        policy: &AccessPolicy<'_>,
    ) -> Result<TelegramPendingReactionApproval, Error> {
        let (chat, incoming, topic) = self.reply_destination(to)?;
        if !policy.allows(to, Interaction::Approval) {
            return Err(Error::WrongDestination);
        }
        let actor = to
            .sender_id()
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or(Error::WrongDestination)?;
        let receipt = self.send_reply(chat, incoming, topic, text, false).await?;
        let message = receipt
            .message_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && *id != incoming)
            .ok_or(Error::Payload)?;
        Ok(TelegramPendingReactionApproval {
            bot: self.bot_id.clone(),
            chat,
            message,
            actor,
            topic: topic.map(|id| id.to_string()),
        })
    }

    /// Explicit opt-in long polling for ordinary messages and individual
    /// approval reactions. Telegram requires the bot to administer the chat;
    /// only supported, enabled reaction emoji can arrive. Do not combine with
    /// ordinary polling or webhooks on the same bot.
    pub async fn poll_with_approval_reactions(
        &self,
        offset: Option<i64>,
        wait_seconds: u8,
    ) -> Result<TelegramApprovalBatch, Error> {
        let batch = self
            .poll_interactions(offset, wait_seconds, false, true)
            .await?;
        let mut approval = TelegramApprovalBatch {
            messages: vec![],
            reactions: vec![],
            next_offset: batch.next_offset,
        };
        for event in batch.events {
            match event {
                TelegramInteractiveEvent::Message(message) => approval.messages.push(message),
                TelegramInteractiveEvent::Reaction(reaction) => approval.reactions.push(reaction),
                TelegramInteractiveEvent::Choice(_) => {}
            }
        }
        Ok(approval)
    }

    /// Long-poll ordinary messages and inline keyboard callbacks. Set
    /// `include_approval_reactions` to also receive individual reactions
    /// (requires Telegram administrator access). Run one poller per bot;
    /// this replaces, rather than runs alongside, the other poll methods.
    pub async fn poll_interactive(
        &self,
        offset: Option<i64>,
        wait_seconds: u8,
        include_approval_reactions: bool,
    ) -> Result<TelegramInteractiveBatch, Error> {
        self.poll_interactions(offset, wait_seconds, true, include_approval_reactions)
            .await
    }

    async fn poll_interactions(
        &self,
        offset: Option<i64>,
        wait_seconds: u8,
        callbacks: bool,
        reactions: bool,
    ) -> Result<TelegramInteractiveBatch, Error> {
        let mut allowed = vec!["message"];
        if callbacks {
            allowed.push("callback_query");
        }
        if reactions {
            allowed.push("message_reaction");
        }
        let payload = self.poll_updates(offset, wait_seconds, &allowed).await?;
        let entries = payload["result"].as_array().ok_or(Error::Payload)?;
        let mut result = TelegramInteractiveBatch {
            events: vec![],
            next_offset: None,
        };
        let mut seen = BTreeSet::new();
        for event in entries {
            let id = event["update_id"]
                .as_i64()
                .filter(|id| *id >= 0)
                .ok_or(Error::Payload)?;
            let next = id.checked_add(1).ok_or(Error::Payload)?;
            result.next_offset = Some(result.next_offset.map_or(next, |old| old.max(next)));
            if offset.is_some_and(|offset| id < offset) || !seen.insert(id) {
                continue;
            }
            if let Some(message) = self.message(id, &event["message"])? {
                result
                    .events
                    .push(TelegramInteractiveEvent::Message(message));
            } else if event["message"].is_null() && event["message_reaction_count"].is_null() {
                if callbacks
                    && event["message_reaction"].is_null()
                    && let Some(callback) =
                        parse_callback(&self.bot_id, id, &event["callback_query"])
                {
                    result
                        .events
                        .push(TelegramInteractiveEvent::Choice(callback));
                } else if reactions
                    && event["callback_query"].is_null()
                    && let Some(mut reaction) = parse_reaction(id, &event["message_reaction"])
                {
                    reaction.bot = self.bot_id.clone();
                    result
                        .events
                        .push(TelegramInteractiveEvent::Reaction(reaction));
                }
            }
        }
        Ok(result)
    }
}

fn choice(value: &Value) -> Option<TelegramApprovalDecision> {
    if value["type"] != "emoji" {
        return None;
    }
    match value["emoji"].as_str()? {
        "👍" => Some(TelegramApprovalDecision::Approve),
        "👎" => Some(TelegramApprovalDecision::Deny),
        _ => None,
    }
}

fn parse_reaction(update_id: i64, value: &Value) -> Option<TelegramApprovalReaction> {
    if !value["actor_chat"].is_null() || value["user"]["is_bot"] != false {
        return None;
    }
    let old = value["old_reaction"].as_array()?;
    let new = value["new_reaction"].as_array()?;
    // The old set must be unchanged, and there must be exactly one addition.
    // Disallow a second choice while an old approval/denial is already set.
    if old.len() >= 32
        || new.len() != old.len() + 1
        || old.iter().enumerate().any(|(i, item)| {
            old[..i].contains(item) || !new.contains(item) || choice(item).is_some()
        })
        || new
            .iter()
            .enumerate()
            .any(|(i, item)| new[..i].contains(item))
    {
        return None;
    }
    let decision = choice(new.iter().find(|item| !old.contains(item))?)?;
    Some(TelegramApprovalReaction {
        bot: String::new(),
        chat: value["chat"]["id"].as_i64().filter(|id| *id != 0)?,
        message: value["message_id"].as_i64().filter(|id| *id > 0)?,
        actor: value["user"]["id"].as_i64().filter(|id| *id > 0)?,
        update_id,
        occurred_at_unix: value["date"].as_i64().filter(|date| *date > 0)?,
        decision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        access::{AccessRule, ContextScope, SenderScope},
        test_support::server,
    };
    use serde_json::json;

    fn reaction(old: Value, new: Value) -> Value {
        json!({"chat":{"id":-10055}, "message_id":385, "user":{"id":81,"is_bot":false},
            "date":1712345678,"old_reaction":old,"new_reaction":new})
    }

    #[test]
    fn ignores_ambiguous_repeat_anonymous_and_bot_updates() {
        let up = json!({"type":"emoji","emoji":"👍"});
        let down = json!({"type":"emoji","emoji":"👎"});
        let heart = json!({"type":"emoji","emoji":"❤"});
        for (old, new) in [
            (json!([up]), json!([])),
            (json!([up]), json!([up])),
            (json!([up]), json!([up, down])),
            (json!([up]), json!([down])),
            (json!([]), json!([up, down])),
            (json!([heart]), json!([up])),
            (json!([]), json!([up, up])),
            (json!([]), json!([{"type":"custom_emoji","emoji":"👍"}])),
        ] {
            assert!(parse_reaction(4, &reaction(old, new)).is_none());
        }
        let good = reaction(json!([]), json!([down]));
        assert_eq!(
            parse_reaction(4, &good).unwrap().decision,
            TelegramApprovalDecision::Deny
        );
        let mut anonymous = good.clone();
        anonymous["actor_chat"] = json!({"id":-10055});
        assert!(parse_reaction(4, &anonymous).is_none());
        let mut bot = good;
        bot["user"]["is_bot"] = json!(true);
        assert!(parse_reaction(4, &bot).is_none());
    }

    #[tokio::test]
    async fn real_connector_paths_bind_provider_prompt_exact_actor_bot_and_topic_policy() {
        let up = json!({"type":"emoji","emoji":"👍"});
        let good = reaction(json!([]), json!([up]));
        let mut wrong_actor = good.clone();
        wrong_actor["user"]["id"] = json!(82);
        let mut wrong_chat = good.clone();
        wrong_chat["chat"]["id"] = json!(-10056);
        let mut wrong_post = good.clone();
        wrong_post["message_id"] = json!(386);
        let poll = json!({"ok":true,"result":[
            {"update_id":7,"message_reaction":good},
            {"update_id":7,"message_reaction":good},
            {"update_id":8,"message_reaction_count":good},
            {"update_id":9,"message_reaction":wrong_actor},
            {"update_id":10,"message_reaction":wrong_chat},
            {"update_id":11,"message_reaction":wrong_post}
        ]});
        let (url, calls) = server(vec![
            (200, "", r#"{"ok":true,"result":{"message_id":385}}"#.into()),
            (200, "", poll.to_string()),
            (200, "", poll.to_string()),
        ]);
        let mut bot = Telegram::new("1:fixture").unwrap();
        bot.origin = url.clone();
        let message = bot
            .message(
                3,
                &json!({
                    "from":{"id":81,"is_bot":false},"chat":{"id":-10055},
                    "message_id":42,"message_thread_id":9,"is_topic_message":true,"text":"fixture"
                }),
            )
            .unwrap()
            .unwrap();
        let permit = AccessRule {
            provider: Provider::Telegram,
            conversation: "-10055",
            context: ContextScope::Thread("9"),
            sender: SenderScope::Exact("81"),
            interaction: Interaction::Approval,
        };
        let rules = [permit];
        let approval = AccessPolicy::new(&rules);
        let generic = [AccessRule {
            interaction: Interaction::Command,
            ..permit
        }];
        assert!(
            bot.post_reaction_approval(&message, "Approve?", &AccessPolicy::new(&generic))
                .await
                .is_err()
        );
        assert!(calls.try_recv().is_err());
        let pending = bot
            .post_reaction_approval(&message, "Approve?", &approval)
            .await
            .unwrap();
        let posted = calls.recv().unwrap();
        assert!(
            posted
                .request
                .starts_with("POST /bot1:fixture/sendMessage ")
        );
        assert_eq!(posted.body["message_thread_id"], 9);
        assert_eq!(pending.source(), (-10055, 385));
        let batch = bot.poll_with_approval_reactions(Some(6), 5).await.unwrap();
        let opened = calls.recv().unwrap();
        assert!(opened.request.starts_with("POST /bot1:fixture/getUpdates "));
        assert_eq!(
            opened.body,
            json!({"timeout":5,"offset":6,"allowed_updates":["message","message_reaction"]})
        );
        assert_eq!(batch.next_offset, Some(12));
        assert_eq!(batch.reactions.len(), 4);
        let attempt = &batch.reactions[0];
        assert_eq!(attempt.update_id(), 7);
        assert_eq!(attempt.occurred_at_unix(), 1712345678);
        assert_eq!(
            pending.admit(attempt, &approval),
            Ok(TelegramApprovalDecision::Approve)
        );
        for mismatch in &batch.reactions[1..] {
            assert_eq!(
                pending.admit(mismatch, &approval),
                Err(Error::WrongDestination)
            );
        }
        let wrong_thread = [AccessRule {
            context: ContextScope::Thread("10"),
            ..permit
        }];
        assert!(
            pending
                .admit(attempt, &AccessPolicy::new(&wrong_thread))
                .is_err()
        );
        assert!(
            pending
                .admit(attempt, &AccessPolicy::new(&generic))
                .is_err()
        );
        let mut other = Telegram::new("2:fixture").unwrap();
        other.origin = url;
        let another = other.poll_with_approval_reactions(None, 0).await.unwrap();
        assert!(pending.admit(&another.reactions[0], &approval).is_err());
    }
}
