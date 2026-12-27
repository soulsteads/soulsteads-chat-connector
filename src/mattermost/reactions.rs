//! Opt-in, exact-scope Mattermost reaction approvals.
use super::{Gateway, Mattermost, REPLY_LIMIT, id};
use crate::{
    ChatContext, Destination, Error, Message, Provider,
    access::{AccessPolicy, Interaction},
    check_text, http,
};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MattermostApprovalDecision {
    Approve,
    Deny,
}

/// A combined authenticated stream. Approval events are never agent messages.
#[non_exhaustive]
pub enum MattermostApprovalEvent {
    Message(Message),
    Reaction(MattermostApprovalReaction),
}

pub struct MattermostApprovalGateway(Gateway);

impl MattermostApprovalGateway {
    pub async fn next_event(&mut self) -> Result<MattermostApprovalEvent, Error> {
        self.0.next_event().await
    }
}

/// Candidate received only from the original authenticated WebSocket.
/// This event alone is not authorization to process an approval.
pub struct MattermostApprovalReaction {
    origin: String,
    bot: String,
    actor: String,
    channel: String,
    post: String,
    decision: MattermostApprovalDecision,
    occurred_at_millis: u64,
}

impl MattermostApprovalReaction {
    pub fn post_id(&self) -> &str {
        &self.post
    }
    pub fn occurred_at_millis(&self) -> u64 {
        self.occurred_at_millis
    }
}

/// Prompt receipt held by the host with its action, expiry, and atomic
/// one-use record. The authoritative thread comes from the original message.
pub struct MattermostPendingReactionApproval {
    origin: String,
    bot: String,
    actor: String,
    channel: String,
    post: String,
    thread: Option<String>,
}

impl MattermostPendingReactionApproval {
    pub fn post_id(&self) -> &str {
        &self.post
    }
}

impl Mattermost {
    /// Opt in to individual added reaction events on the existing authenticated gateway.
    pub async fn connect_with_approval_reactions(
        &self,
    ) -> Result<MattermostApprovalGateway, Error> {
        self.connect_inner(true)
            .await
            .map(MattermostApprovalGateway)
    }

    async fn require_human_approver(&self, actor: &str) -> Result<(), Error> {
        let user = http::body_json(
            self.client
                .get(self.endpoint(&["users", actor]))
                .header(reqwest::header::AUTHORIZATION, self.auth.clone()),
        )
        .await?;
        // Mattermost omits false is_bot from human User JSON.
        if id(&user["id"]) != Some(actor)
            || user["delete_at"].as_u64() != Some(0)
            || !matches!(user["is_bot"], Value::Null | Value::Bool(false))
        {
            return Err(Error::WrongDestination);
        }
        Ok(())
    }

    /// Publish an action-specific prompt for an admitted human. Tell the user
    /// ✅ approves and ❌ denies. This does not add a reaction or execute work.
    pub async fn post_reaction_approval(
        &self,
        to: &Message,
        text: &str,
        policy: &AccessPolicy<'_>,
    ) -> Result<MattermostPendingReactionApproval, Error> {
        let channel = match to.destination.as_ref() {
            Destination::Mattermost {
                origin,
                bot,
                channel,
                ..
            } if origin == self.api.as_str() && bot == &self.bot_id => channel,
            _ => return Err(Error::WrongDestination),
        };
        let thread = match to.context() {
            ChatContext::Main => None,
            ChatContext::Thread(root) => Some(root),
            ChatContext::Unknown => return Err(Error::WrongDestination),
        };
        if !policy.allows(to, Interaction::Approval) {
            return Err(Error::WrongDestination);
        }
        let text = text.replace('@', "@\u{200b}");
        check_text(&text, REPLY_LIMIT)?;
        self.require_human_approver(to.sender_id()).await?;
        let root = thread.unwrap_or_default();
        let posted = http::body_json(
            self.client
                .post(self.endpoint(&["posts"]))
                .query(&[("silent", "true")])
                .header(reqwest::header::AUTHORIZATION, self.auth.clone())
                .json(&json!({"channel_id":channel,"root_id":root,"message":text})),
        )
        .await?;
        if id(&posted["user_id"]) != Some(self.bot_id.as_str())
            || id(&posted["channel_id"]) != Some(channel)
            || posted["root_id"].as_str() != Some(root)
        {
            return Err(Error::Payload);
        }
        let post = id(&posted["id"])
            .filter(|post| *post != to.event_id())
            .ok_or(Error::Payload)?;
        Ok(MattermostPendingReactionApproval {
            origin: self.api.as_str().into(),
            bot: self.bot_id.clone(),
            actor: to.sender_id().into(),
            channel: channel.clone(),
            post: post.into(),
            thread: thread.map(str::to_owned),
        })
    }

    /// Returns a typed choice only. The host must check expiry and atomically
    /// consume the pending action before applying an authorization decision.
    pub async fn admit_approval_reaction(
        &self,
        pending: &MattermostPendingReactionApproval,
        reaction: &MattermostApprovalReaction,
        policy: &AccessPolicy<'_>,
    ) -> Result<MattermostApprovalDecision, Error> {
        let context = pending
            .thread
            .as_deref()
            .map_or(ChatContext::Main, ChatContext::Thread);
        if pending.origin != self.api.as_str()
            || pending.bot != self.bot_id
            || reaction.origin != pending.origin
            || reaction.bot != pending.bot
            || reaction.channel != pending.channel
            || reaction.post != pending.post
            || reaction.actor != pending.actor
            || !policy.matches(
                Provider::Mattermost,
                &pending.channel,
                context,
                &pending.actor,
                Interaction::Approval,
            )
        {
            return Err(Error::WrongDestination);
        }
        self.require_human_approver(&pending.actor).await?;
        Ok(reaction.decision)
    }
}

pub(super) fn parse(packet: &Value, origin: &str, bot: &str) -> Option<MattermostApprovalReaction> {
    if packet["event"] != "reaction_added" {
        return None;
    }
    let value: Value = serde_json::from_str(packet["data"]["reaction"].as_str()?).ok()?;
    let channel = id(&value["channel_id"])?;
    if id(&packet["broadcast"]["channel_id"]) != Some(channel)
        || value["delete_at"].as_u64() != Some(0)
        || !(value["remote_id"].is_null() || value["remote_id"] == "")
    {
        return None;
    }
    let actor = id(&value["user_id"])?;
    if actor == bot {
        return None;
    }
    let decision = match value["emoji_name"].as_str()? {
        "white_check_mark" => MattermostApprovalDecision::Approve,
        "x" => MattermostApprovalDecision::Deny,
        _ => return None,
    };
    Some(MattermostApprovalReaction {
        origin: origin.into(),
        bot: bot.into(),
        actor: actor.into(),
        channel: channel.into(),
        post: id(&value["post_id"])?.into(),
        decision,
        occurred_at_millis: value["create_at"].as_u64().filter(|t| *t > 0)?,
    })
}
