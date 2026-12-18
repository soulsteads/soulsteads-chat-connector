//! Bot-issued Slack approval prompt and signed reaction candidates.
use super::{Slack, required_id, required_timestamp};
use crate::{
    ChatContext, Error, Message,
    access::{AccessPolicy, Interaction},
    check_text, http,
};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approve,
    Deny,
}

impl ApprovalDecision {
    fn reaction(self) -> &'static str {
        match self {
            Self::Approve => "white_check_mark",
            Self::Deny => "x",
        }
    }
}

pub struct ApprovalPrompt {
    origin: Message,
    team: String,
    app: String,
    timestamp: String,
    failed_seeds: Vec<(ApprovalDecision, Error)>,
}

impl ApprovalPrompt {
    pub fn original_message(&self) -> &Message {
        &self.origin
    }
    pub fn message_timestamp(&self) -> &str {
        &self.timestamp
    }
    /// The prompt was already delivered. Do not blindly retry it.
    pub fn failed_seeds(&self) -> &[(ApprovalDecision, Error)] {
        &self.failed_seeds
    }
}

/// A verified reaction addition, not an executed or consumed decision.
pub struct ApprovalReaction<'a> {
    event_id: String,
    prompt: &'a ApprovalPrompt,
    decision: ApprovalDecision,
}

impl ApprovalReaction<'_> {
    pub fn event_id(&self) -> &str {
        &self.event_id
    }
    pub fn prompt(&self) -> &ApprovalPrompt {
        self.prompt
    }
    /// Recheck current policy before the host atomically claims the prompt.
    pub fn authorized_decision(&self, policy: &AccessPolicy<'_>) -> Option<ApprovalDecision> {
        policy
            .allows(self.prompt.original_message(), Interaction::Approval)
            .then_some(self.decision)
    }
}

impl Slack {
    /// Post an authorized approval in the exact origin context and seed ✅/❌.
    /// A failed reaction seed is reported on the handle, not by reposting.
    pub async fn post_approval_reactions(
        &self,
        to: &Message,
        text: &str,
        policy: &AccessPolicy<'_>,
    ) -> Result<ApprovalPrompt, Error> {
        if !policy.allows(to, Interaction::Approval) {
            return Err(Error::Authentication);
        }
        let (channel, root) = self.reply_destination(to)?;
        let scope = match to.context() {
            ChatContext::Main => None,
            ChatContext::Thread(thread) if thread == root => Some(root),
            _ => return Err(Error::WrongDestination),
        };
        check_text(text, 3800)?;
        let escaped = text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let prompt_text = format!("{escaped}\n✅ Approve · ❌ Deny");
        check_text(&prompt_text, 4000)?;
        let mut body = json!({"channel":channel,"text":prompt_text,
            "mrkdwn":false,"parse":"none","link_names":false,"unfurl_links":false,"unfurl_media":false});
        if let Some(thread) = scope {
            body["thread_ts"] = json!(thread);
        }
        let data = http::json(
            self.client
                .post(format!("{}/api/chat.postMessage", self.origin))
                .bearer_auth(&self.token)
                .json(&body),
        )
        .await?;
        if data["channel"] != channel {
            return Err(Error::Payload);
        }
        let timestamp = required_timestamp(&data["ts"])?;
        let mut failed_seeds = Vec::new();
        for decision in [ApprovalDecision::Approve, ApprovalDecision::Deny] {
            if let Err(error) = http::json(self.client.post(format!("{}/api/reactions.add",self.origin))
                .bearer_auth(&self.token).json(&json!({"channel":channel,"timestamp":timestamp,"name":decision.reaction()}))).await {
                failed_seeds.push((decision,error));
            }
        }
        Ok(ApprovalPrompt {
            origin: to.clone(),
            team: self.workspace.clone(),
            app: self.app.clone(),
            timestamp: timestamp.into(),
            failed_seeds,
        })
    }

    /// Verify the original Events API JSON body. Only reaction_added on the
    /// originally posted message can yield a candidate; an unmatched event
    /// returns None. Host owns expiry, replay and atomic single-use.
    pub fn approval_reaction<'a>(
        &self,
        prompt: &'a ApprovalPrompt,
        timestamp: &str,
        signature: &str,
        body: &[u8],
        policy: &AccessPolicy<'_>,
    ) -> Result<Option<ApprovalReaction<'a>>, Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Authentication)?
            .as_secs();
        self.approval_reaction_at(prompt, timestamp, signature, body, now, policy)
    }

    pub(super) fn approval_reaction_at<'a>(
        &self,
        prompt: &'a ApprovalPrompt,
        timestamp: &str,
        signature: &str,
        body: &[u8],
        now: u64,
        policy: &AccessPolicy<'_>,
    ) -> Result<Option<ApprovalReaction<'a>>, Error> {
        self.verify_signature(timestamp, signature, body, now)?;
        let data: Value = serde_json::from_slice(body).map_err(|_| Error::Payload)?;
        self.resolve_approval_reaction(prompt, &data, policy)
    }

    pub(super) fn resolve_approval_reaction<'a>(
        &self,
        prompt: &'a ApprovalPrompt,
        data: &Value,
        policy: &AccessPolicy<'_>,
    ) -> Result<Option<ApprovalReaction<'a>>, Error> {
        let event = &data["event"];
        if data["type"] != "event_callback" || event["type"] != "reaction_added" {
            return Ok(None);
        }
        let decision = match event["reaction"].as_str() {
            Some("white_check_mark") => ApprovalDecision::Approve,
            Some("x") => ApprovalDecision::Deny,
            _ => return Ok(None),
        };
        if prompt.team != self.workspace
            || prompt.app != self.app
            || data["team_id"] != prompt.team
            || data["api_app_id"] != prompt.app
            || event["item"]["type"] != "message"
            || required_id(&event["user"])? != prompt.origin.sender_id()
            || required_id(&event["item"]["channel"])? != prompt.origin.conversation_id()
            || required_timestamp(&event["item"]["ts"])? != prompt.timestamp
            || !policy.allows(&prompt.origin, Interaction::Approval)
        {
            return Ok(None);
        }
        Ok(Some(ApprovalReaction {
            event_id: required_id(&data["event_id"])?.into(),
            prompt,
            decision,
        }))
    }
}
