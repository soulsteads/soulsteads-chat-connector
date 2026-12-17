//! Opaque candidates from the authenticated Slack socket, not executed actions.
use crate::slack::{
    ApprovalPrompt, ApprovalReaction, PostedMenu, Slack, required_id, required_timestamp,
};
use crate::{Error, access::AccessPolicy};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A native Block Kit selection acknowledged on the socket. Acknowledgement
/// does not authorize the choice. Look up the pending menu by channel and
/// exact post timestamp, then call `authorize` with current policy.
pub struct SlackSocketChoice {
    data: Value,
    replay_key: String,
}

impl SlackSocketChoice {
    pub(super) fn parse(slack: &Slack, body: &Value) -> Option<Self> {
        if body["type"] != "block_actions"
            || body["api_app_id"] != slack.app
            || body["team"]["id"] != slack.workspace
            || body["container"]["type"] != "message"
            || body["container"]["is_ephemeral"] == true
        {
            return None;
        }
        let channel = required_id(&body["channel"]["id"]).ok()?;
        let actor = required_id(&body["user"]["id"]).ok()?;
        if required_id(&body["container"]["channel_id"]).ok()? != channel {
            return None;
        }
        let post = required_timestamp(&body["container"]["message_ts"]).ok()?;
        let [action] = body["actions"].as_array()?.as_slice() else {
            return None;
        };
        let action_ts = required_timestamp(&action["action_ts"]).ok()?;
        let block = action["block_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 60)?;
        let action_id = action["action_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 121)?;
        let kind = action["type"]
            .as_str()
            .filter(|s| matches!(*s, "button" | "static_select"))?;
        let value = if kind == "button" {
            &action["value"]
        } else {
            &action["selected_option"]["value"]
        };
        let value = value.as_str().filter(|s| !s.is_empty() && s.len() <= 60)?;
        let mut hash = Sha256::new();
        hash.update(b"soulsteads.slack.socket.choice.v1\0");
        for part in [
            slack.app.as_str(),
            slack.workspace.as_str(),
            channel,
            post,
            actor,
            block,
            action_id,
            action_ts,
        ] {
            // Length-prefix every part to remove delimiter ambiguity.
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        let mut data = json!({
            "type":"block_actions","api_app_id":slack.app,"team":{"id":slack.workspace},
            "user":{"id":actor},"channel":{"id":channel},
            "container":{"type":"message","channel_id":channel,"message_ts":post},
            "message":{}, "actions":[{"type":kind,"block_id":block,"action_id":action_id}]
        });
        // Only these provider fields are consulted by the shared menu resolver.
        // Deliberately keep no response URL, trigger, token, or message body.
        for (where_, key) in [
            ("message", "ts"),
            ("message", "thread_ts"),
            ("container", "thread_ts"),
        ] {
            if let Some(field) = body[where_].get(key) {
                if !field.is_null() {
                    required_timestamp(field).ok()?;
                }
                data[where_][key] = field.clone();
            }
        }
        if kind == "button" {
            data["actions"][0]["value"] = json!(value);
        } else {
            data["actions"][0]["selected_option"] = json!({"value":value});
        }
        Some(Self {
            data,
            replay_key: format!("{:x}", hash.finalize()),
        })
    }

    pub fn channel_id(&self) -> &str {
        self.data["channel"]["id"]
            .as_str()
            .expect("validated channel")
    }

    pub fn message_timestamp(&self) -> &str {
        self.data["container"]["message_ts"]
            .as_str()
            .expect("validated timestamp")
    }

    /// Claims should be atomic and scoped to the installation. Redelivery
    /// may change envelope ID; the provider's original action time is bound.
    pub fn replay_key(&self) -> &str {
        &self.replay_key
    }

    /// Re-check exact installation, message, context, actor and Command grant.
    /// The host must still enforce expiry and atomically consume the menu.
    pub fn authorize<'a>(
        &self,
        slack: &Slack,
        menu: &'a PostedMenu,
        policy: &AccessPolicy<'_>,
    ) -> Result<&'a str, Error> {
        slack.resolve_menu_action(menu, &self.data, policy)
    }
}

/// An approval-reaction candidate on the authenticated socket; not a result.
/// The host must look up the prompt and apply current Approval policy.
pub struct SlackSocketReaction {
    data: Value,
}

impl SlackSocketReaction {
    pub(super) fn parse(slack: &Slack, body: &Value) -> Option<Self> {
        let event = &body["event"];
        if body["type"] != "event_callback"
            || body["team_id"] != slack.workspace
            || body["api_app_id"] != slack.app
            || event["type"] != "reaction_added"
            || event["item"]["type"] != "message"
            || !matches!(event["reaction"].as_str(), Some("white_check_mark" | "x"))
        {
            return None;
        }
        let channel = required_id(&event["item"]["channel"]).ok()?;
        let actor = required_id(&event["user"]).ok()?;
        let post = required_timestamp(&event["item"]["ts"]).ok()?;
        let event_id = required_id(&body["event_id"]).ok()?;
        Some(Self {
            data: json!({
                "type":"event_callback","api_app_id":slack.app,"team_id":slack.workspace,"event_id":event_id,
                "event":{"type":"reaction_added","reaction":event["reaction"],"user":actor,
                    "item":{"type":"message","channel":channel,"ts":post}}
            }),
        })
    }

    pub fn channel_id(&self) -> &str {
        self.data["event"]["item"]["channel"]
            .as_str()
            .expect("validated channel")
    }

    pub fn message_timestamp(&self) -> &str {
        self.data["event"]["item"]["ts"]
            .as_str()
            .expect("validated timestamp")
    }

    /// Resolve only against the exact pending prompt/actor and current policy.
    /// Claim its event ID and prompt atomically and check expiry before acting.
    pub fn authorize<'a>(
        &self,
        slack: &Slack,
        prompt: &'a ApprovalPrompt,
        policy: &AccessPolicy<'_>,
    ) -> Result<Option<ApprovalReaction<'a>>, Error> {
        slack.resolve_approval_reaction(prompt, &self.data, policy)
    }
}
