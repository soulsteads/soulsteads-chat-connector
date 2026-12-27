//! Slack Block Kit menus bound to an exact installation, actor and posted message.
use super::{Slack, required_id, required_timestamp};
use crate::{ChatContext, Error, Message, check_text, http};
use crate::{
    Provider,
    access::{AccessPolicy, Interaction},
};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

/// A host-supplied choice. IDs are machine tokens, labels are plain text.
#[derive(Clone, Copy)]
pub struct MenuChoice<'a> {
    pub id: &'a str,
    pub label: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuStyle {
    Dropdown,
    Buttons,
}

/// Binding returned by Slack after posting. Store it in the host's pending
/// state and enforce expiry and single use before honoring any returned choice.
pub struct PostedMenu {
    team: String,
    app: String,
    actor: String,
    channel: String,
    root: Option<String>,
    post: String,
    id: String,
    choices: Vec<String>,
    style: MenuStyle,
}

impl PostedMenu {
    pub fn message_id(&self) -> &str {
        &self.post
    }
    pub fn thread_id(&self) -> Option<&str> {
        self.root.as_deref()
    }

    fn authorize(&self, policy: &AccessPolicy<'_>) -> Result<(), Error> {
        let context = self
            .root
            .as_deref()
            .map_or(ChatContext::Main, ChatContext::Thread);
        if policy.matches(
            Provider::Slack,
            &self.channel,
            context,
            &self.actor,
            Interaction::Command,
        ) {
            Ok(())
        } else {
            Err(Error::WrongDestination)
        }
    }
}

fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 60
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn label(s: &str) -> bool {
    !s.trim().is_empty() && s.encode_utf16().count() <= 75 && !s.chars().any(char::is_control)
}

impl Slack {
    /// Post a menu in the original channel or existing thread.
    /// Requires the original actor to have a current Command grant.
    /// Use a fresh opaque menu ID for each pending interaction.
    pub async fn post_menu(
        &self,
        to: &Message,
        text: &str,
        menu_id: &str,
        style: MenuStyle,
        choices: &[MenuChoice<'_>],
        policy: &AccessPolicy<'_>,
    ) -> Result<PostedMenu, Error> {
        let (channel, destination_root) = self.reply_destination(to)?;
        if !policy.allows(to, Interaction::Command) {
            return Err(Error::WrongDestination);
        }
        let root = match to.context() {
            ChatContext::Main => None,
            ChatContext::Thread(root) if root == destination_root => Some(root),
            _ => return Err(Error::WrongDestination),
        };
        check_text(text, 3000)?;
        let maximum = if style == MenuStyle::Buttons { 5 } else { 25 };
        if !key(menu_id)
            || choices.is_empty()
            || choices.len() > maximum
            || choices.iter().enumerate().any(|(i, c)| {
                !key(c.id) || !label(c.label) || choices[..i].iter().any(|p| p.id == c.id)
            })
        {
            return Err(Error::Configuration);
        }
        let elements: Vec<_> = match style {
            MenuStyle::Dropdown => vec![json!({
                "type":"static_select","action_id":menu_id,
                "placeholder":{"type":"plain_text","text":"Choose an option"},
                "options":choices.iter().map(|c|json!({
                    "text":{"type":"plain_text","text":c.label},"value":c.id
                })).collect::<Vec<_>>()
            })],
            MenuStyle::Buttons => choices
                .iter()
                .map(|c| {
                    json!({
                        "type":"button","action_id":format!("{menu_id}:{}",c.id),"value":c.id,
                        "text":{"type":"plain_text","text":c.label}
                    })
                })
                .collect(),
        };
        let fallback = text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let mut body = json!({
            "channel":channel,"text":fallback,"mrkdwn":false,
            "parse":"none","link_names":false,"unfurl_links":false,"unfurl_media":false,
            "blocks":[{"type":"section","text":{"type":"plain_text","text":text}},
                {"type":"actions","block_id":menu_id,"elements":elements}]
        });
        if let Some(root) = root {
            body["thread_ts"] = json!(root);
        }
        let result = http::json(
            self.client
                .post(format!("{}/api/chat.postMessage", self.origin))
                .bearer_auth(&self.token)
                .json(&body),
        )
        .await?;
        if result["channel"] != channel {
            return Err(Error::Payload);
        }
        let post = required_timestamp(&result["ts"])?;
        Ok(PostedMenu {
            team: self.workspace.clone(),
            app: self.app.clone(),
            actor: to.sender_id().into(),
            channel: channel.into(),
            root: root.map(str::to_owned),
            post: post.into(),
            id: menu_id.into(),
            choices: choices.iter().map(|c| c.id.into()).collect(),
            style,
        })
    }

    /// Verify and resolve the original Slack `application/x-www-form-urlencoded`
    /// body. Acknowledge Slack promptly; execution, expiry and replay protection
    /// remain host-owned. The original actor needs a current Command grant.
    pub fn menu_action<'a>(
        &self,
        menu: &'a PostedMenu,
        timestamp: &str,
        signature: &str,
        body: &[u8],
        policy: &AccessPolicy<'_>,
    ) -> Result<&'a str, Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Authentication)?
            .as_secs();
        self.menu_action_at(menu, timestamp, signature, body, now, policy)
    }

    pub(super) fn menu_action_at<'a>(
        &self,
        menu: &'a PostedMenu,
        timestamp: &str,
        signature: &str,
        body: &[u8],
        now: u64,
        policy: &AccessPolicy<'_>,
    ) -> Result<&'a str, Error> {
        self.verify_signature(timestamp, signature, body, now)?;
        let mut fields =
            reqwest::Url::parse("https://slack.com/").map_err(|_| Error::Configuration)?;
        fields.set_query(Some(std::str::from_utf8(body).map_err(|_| Error::Payload)?));
        let mut decoded = fields.query_pairs();
        let (name, payload) = decoded.next().ok_or(Error::Payload)?;
        if name != "payload" || decoded.next().is_some() {
            return Err(Error::Payload);
        }
        let data: Value = serde_json::from_str(&payload).map_err(|_| Error::Payload)?;
        self.resolve_menu_action(menu, &data, policy)
    }

    pub(super) fn resolve_menu_action<'a>(
        &self,
        menu: &'a PostedMenu,
        data: &Value,
        policy: &AccessPolicy<'_>,
    ) -> Result<&'a str, Error> {
        menu.authorize(policy)?;
        if data["type"] != "block_actions" {
            return Err(Error::Unsupported);
        }
        if menu.app != self.app
            || menu.team != self.workspace
            || data["api_app_id"] != menu.app
            || required_id(&data["team"]["id"])? != menu.team
            || required_id(&data["user"]["id"])? != menu.actor
            || required_id(&data["channel"]["id"])? != menu.channel
            || data["container"]["type"] != "message"
            || required_id(&data["container"]["channel_id"])? != menu.channel
            || required_timestamp(&data["container"]["message_ts"])? != menu.post
            || data["message"].get("ts").is_some_and(|v| *v != menu.post)
            || [&data["message"], &data["container"]].iter().any(|source| {
                source.get("thread_ts").is_some_and(|v| {
                    !v.is_null() && (menu.root.is_none() || v.as_str() != menu.root.as_deref())
                })
            })
        {
            return Err(Error::WrongDestination);
        }
        let a = data["actions"]
            .as_array()
            .filter(|a| a.len() == 1)
            .ok_or(Error::Payload)?;
        let a = &a[0];
        if a["block_id"] != menu.id {
            return Err(Error::WrongDestination);
        }
        let value = match menu.style {
            MenuStyle::Dropdown if a["type"] == "static_select" && a["action_id"] == menu.id => {
                a["selected_option"]["value"].as_str()
            }
            MenuStyle::Buttons if a["type"] == "button" => a["value"]
                .as_str()
                .filter(|v| key(v) && a["action_id"] == format!("{}:{v}", menu.id)),
            _ => None,
        }
        .ok_or(Error::Payload)?;
        menu.choices
            .iter()
            .map(String::as_str)
            .find(|v| *v == value)
            .ok_or(Error::Payload)
    }
}
