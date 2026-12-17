//! Bound Unicode approval reactions for a single opted-in Discord guild.
use super::{Discord, id};
use crate::{
    ChatContext, Destination, Error, Message, Provider,
    access::{AccessPolicy, Interaction},
    check_text, http,
};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde_json::{Value, json};
use std::sync::Arc;

const CHOICES: [&str; 2] = ["✅", "❌"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiscordApprovalDecision {
    Approve,
    Deny,
}

/// An authenticated Discord Gateway event, not an admitted approval.
pub struct DiscordApprovalReaction {
    identity: Arc<()>,
    guild: String,
    channel: String,
    post: String,
    actor: String,
    decision: DiscordApprovalDecision,
}

impl DiscordApprovalReaction {
    /// An untrusted routing hint until admission against a pending prompt.
    pub fn post_id(&self) -> &str {
        &self.post
    }
}

/// Retain this receipt privately and with a short expiry. After validating a
/// reaction, the host must atomically consume pending state and recheck any
/// task-specific authorization. No method here executes or approves a tool.
pub struct DiscordPendingReactionApproval {
    identity: Arc<()>,
    guild: String,
    channel: String,
    post: String,
    actor: String,
    thread: Option<String>,
}

impl DiscordPendingReactionApproval {
    pub fn post_id(&self) -> &str {
        &self.post
    }

    /// Verify the exact originating installation, guild, physical channel,
    /// posted message and actor, and require the host's current Approval grant.
    pub fn admit(
        &self,
        reaction: &DiscordApprovalReaction,
        policy: &AccessPolicy<'_>,
    ) -> Result<DiscordApprovalDecision, Error> {
        if !Arc::ptr_eq(&self.identity, &reaction.identity)
            || self.guild != reaction.guild
            || self.channel != reaction.channel
            || self.post != reaction.post
            || self.actor != reaction.actor
            || !policy.matches(
                Provider::Discord,
                &self.channel,
                self.thread
                    .as_deref()
                    .map_or(ChatContext::Main, ChatContext::Thread),
                &self.actor,
                Interaction::Approval,
            )
        {
            return Err(Error::WrongDestination);
        }
        Ok(reaction.decision)
    }
}

pub(super) fn parse(
    data: &Value,
    bot: &str,
    guild: &str,
    identity: &Arc<()>,
) -> Option<DiscordApprovalReaction> {
    let actor = id(&data["user_id"])?;
    let user = &data["member"]["user"];
    if actor == bot
        || id(&user["id"]) != Some(actor)
        || !matches!(user["bot"], Value::Null | Value::Bool(false))
        || !matches!(user["system"], Value::Null | Value::Bool(false))
        || id(&data["guild_id"]) != Some(guild)
        || (!data["message_author_id"].is_null() && id(&data["message_author_id"]) != Some(bot))
        || !matches!(data["burst"], Value::Null | Value::Bool(false))
        || (!data["type"].is_null() && data["type"].as_u64() != Some(0))
        || !data["emoji"]["id"].is_null()
    {
        return None;
    }
    let decision = match data["emoji"]["name"].as_str()? {
        "✅" => DiscordApprovalDecision::Approve,
        "❌" => DiscordApprovalDecision::Deny,
        _ => return None,
    };
    Some(DiscordApprovalReaction {
        identity: identity.clone(),
        guild: guild.into(),
        channel: id(&data["channel_id"])?.into(),
        post: id(&data["message_id"])?.into(),
        actor: actor.into(),
        decision,
    })
}

impl Discord {
    /// Reply to a resolved guild message and seed ✅ and ❌ on the resulting
    /// bot message. The original actor needs an explicit Approval grant.
    /// If delivery or seeding fails, do not retry automatically: a visible
    /// message may exist, but no receipts will admit a reaction to it.
    pub async fn post_reaction_approval(
        &self,
        to: &Message,
        text: &str,
        policy: &AccessPolicy<'_>,
    ) -> Result<DiscordPendingReactionApproval, Error> {
        let (channel, source, guild) = match to.destination.as_ref() {
            Destination::Discord {
                bot,
                channel,
                message,
                guild: Some(guild),
                ..
            } if bot == &self.bot_id => (channel, message, guild),
            _ => return Err(Error::WrongDestination),
        };
        if !policy.allows(to, Interaction::Approval) {
            return Err(Error::WrongDestination);
        }
        let text = format!("{text}\n\n✅ Approve · ❌ Deny");
        check_text(&text, 2000)?;
        let mut auth = HeaderValue::from_str(&format!("Bot {}", self.token))
            .map_err(|_| Error::Configuration)?;
        auth.set_sensitive(true);
        let result = http::body_json(
            self.client
                .post(format!("{}/channels/{channel}/messages", self.api))
                .header(AUTHORIZATION, auth.clone())
                .json(&json!({
                    "content":text,"flags":4,
                    "allowed_mentions":{"parse":[],"replied_user":false},
                    "message_reference":{"message_id":source,"channel_id":channel,
                        "guild_id":guild,"fail_if_not_exists":true}
                })),
        )
        .await?;
        let post = id(&result["id"]).ok_or(Error::Payload)?;
        if id(&result["channel_id"]) != Some(channel)
            || id(&result["author"]["id"]) != Some(self.bot_id.as_str())
            || (!result["guild_id"].is_null() && id(&result["guild_id"]) != Some(guild))
        {
            return Err(Error::Payload);
        }
        for choice in CHOICES {
            let mut url = reqwest::Url::parse(&self.api).map_err(|_| Error::Configuration)?;
            url.path_segments_mut()
                .map_err(|_| Error::Configuration)?
                .extend([
                    "channels",
                    channel,
                    "messages",
                    post,
                    "reactions",
                    choice,
                    "@me",
                ]);
            http::checked(self.client.put(url).header(AUTHORIZATION, auth.clone())).await?;
        }
        Ok(DiscordPendingReactionApproval {
            identity: self.connection_identity.clone(),
            guild: guild.clone(),
            channel: channel.clone(),
            post: post.into(),
            actor: to.sender_id().into(),
            thread: to.thread_id().map(str::to_owned),
        })
    }
}
