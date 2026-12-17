//! Guild-scoped Discord message components; callbacks do not execute choices.
use super::{Discord, id};
use crate::{
    ChatContext, Destination, Error, Message,
    access::{AccessPolicy, Interaction},
    check_text, http,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

/// Permission required both to issue the menu and to resolve a click.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChoiceIntent {
    Command,
    Approval,
}
impl ChoiceIntent {
    fn interaction(self) -> Interaction {
        match self {
            Self::Command => Interaction::Command,
            Self::Approval => Interaction::Approval,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiscordChoiceStyle {
    Buttons,
    Select,
}
#[derive(Clone, Copy, Debug)]
pub struct DiscordChoice<'a> {
    pub id: &'a str,
    pub label: &'a str,
}

/// Configuration for a host-issued menu. Use a fresh opaque ID each time.
pub struct DiscordMenuSpec<'a> {
    pub id: &'a str,
    pub intent: ChoiceIntent,
    pub style: DiscordChoiceStyle,
    pub choices: &'a [DiscordChoice<'a>],
}

/// A host-owned pending choice bound to the exact provider-issued post.
pub struct DiscordChoiceMenu {
    identity: Arc<()>,
    origin: Message,
    intent: ChoiceIntent,
    guild: String,
    channel: String,
    post: String,
    menu: String,
    style: DiscordChoiceStyle,
    choices: Vec<String>,
}
impl DiscordChoiceMenu {
    pub fn message_id(&self) -> &str {
        &self.post
    }
    pub fn original_message(&self) -> &Message {
        &self.origin
    }

    /// Resolve one expected click against current policy. The caller still
    /// checks expiry and atomically claims the pending choice before acting.
    pub fn authorized_choice<'a>(
        &'a self,
        interaction: &ComponentInteraction,
        policy: &AccessPolicy<'_>,
    ) -> Option<&'a str> {
        if !Arc::ptr_eq(&self.identity, &interaction.identity)
            || interaction.guild != self.guild
            || interaction.channel != self.channel
            || interaction.actor != self.origin.sender_id()
            || interaction.post != self.post
            || !policy.allows(&self.origin, self.intent.interaction())
            || Instant::now() >= interaction.deadline
        {
            return None;
        }
        match self.style {
            DiscordChoiceStyle::Buttons
                if interaction.component == 2 && interaction.value.is_none() =>
            {
                self.choices.iter().find(|candidate| {
                    interaction.custom_id == format!("{}:{}", self.menu, candidate)
                })
            }
            DiscordChoiceStyle::Select
                if interaction.component == 3 && interaction.custom_id == self.menu =>
            {
                self.choices
                    .iter()
                    .find(|choice| Some(choice.as_str()) == interaction.value.as_deref())
            }
            _ => None,
        }
        .map(String::as_str)
    }
}

/// A native single button/select interaction from Discord's authenticated
/// Gateway. Not Clone or Debug: callback token and one-shot semantics.
pub struct ComponentInteraction {
    identity: Arc<()>,
    id: String,
    token: String,
    guild: String,
    channel: String,
    post: String,
    actor: String,
    component: u64,
    custom_id: String,
    value: Option<String>,
    deadline: Instant,
}
impl ComponentInteraction {
    pub fn event_id(&self) -> &str {
        &self.id
    }
    pub fn message_id(&self) -> &str {
        &self.post
    }
}

fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(super) fn parse(
    data: &Value,
    bot: &str,
    guild: &str,
    identity: &Arc<()>,
) -> Option<ComponentInteraction> {
    if data["type"] != 3
        || id(&data["application_id"]) != Some(bot)
        || id(&data["guild_id"]) != Some(guild)
        || id(&data["message"]["author"]["id"]) != Some(bot)
        || data["member"]["user"]["bot"] == true
    {
        return None;
    }
    let channel = id(&data["channel_id"]).or_else(|| id(&data["channel"]["id"]))?;
    if id(&data["message"]["channel_id"]) != Some(channel)
        || data["channel"]
            .get("id")
            .is_some_and(|v| id(v) != Some(channel))
    {
        return None;
    }
    let args = &data["data"];
    let component = args["component_type"]
        .as_u64()
        .filter(|i| matches!(i, 2 | 3))?;
    let custom_id = args["custom_id"].as_str().filter(|s| {
        !s.is_empty() && s.len() < 100 && s.split(':').count() <= 2 && s.split(':').all(key)
    })?;
    let value = if component == 3 {
        let values = args["values"].as_array().filter(|items| items.len() == 1)?;
        Some(values[0].as_str().filter(|s| key(s))?.to_owned())
    } else {
        if !args["values"].is_null() {
            return None;
        }
        None
    };
    let token = data["token"].as_str().filter(|t| {
        !t.is_empty()
            && t.len() <= 256
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    })?;
    Some(ComponentInteraction {
        identity: identity.clone(),
        id: id(&data["id"])?.into(),
        token: token.into(),
        guild: guild.into(),
        channel: channel.into(),
        post: id(&data["message"]["id"])?.into(),
        actor: id(&data["member"]["user"]["id"])?.into(),
        component,
        custom_id: custom_id.into(),
        value,
        deadline: Instant::now() + Duration::from_millis(2500),
    })
}

impl Discord {
    /// Reply with native buttons (up to five) or a static single-select (up to
    /// 25) in the exact main channel or thread, never widening access.
    pub async fn post_choice_menu(
        &self,
        to: &Message,
        text: &str,
        spec: DiscordMenuSpec<'_>,
        policy: &AccessPolicy<'_>,
    ) -> Result<DiscordChoiceMenu, Error> {
        let DiscordMenuSpec {
            id: menu_id,
            intent,
            style,
            choices,
        } = spec;
        if !policy.allows(to, intent.interaction()) {
            return Err(Error::Authentication);
        }
        let Destination::Discord {
            bot,
            guild: Some(guild),
            channel,
            message,
            ..
        } = to.destination.as_ref()
        else {
            return Err(Error::WrongDestination);
        };
        if bot != &self.bot_id
            || !matches!(to.context(), ChatContext::Main | ChatContext::Thread(_))
        {
            return Err(Error::WrongDestination);
        }
        check_text(text, 2000)?;
        let cap = if style == DiscordChoiceStyle::Buttons {
            5
        } else {
            25
        };
        let label_cap = if style == DiscordChoiceStyle::Buttons {
            80
        } else {
            100
        };
        if !key(menu_id)
            || choices.is_empty()
            || choices.len() > cap
            || choices.iter().enumerate().any(|(i, c)| {
                !key(c.id)
                    || c.label.trim().is_empty()
                    || c.label.encode_utf16().count() > label_cap
                    || c.label.chars().any(char::is_control)
                    || choices[..i].iter().any(|p| p.id == c.id)
            })
        {
            return Err(Error::Configuration);
        }
        let components: Vec<Value> = match style {
            DiscordChoiceStyle::Buttons => choices
                .iter()
                .map(|choice| {
                    json!({"type":2,"style":2,
                "custom_id":format!("{menu_id}:{}",choice.id),"label":choice.label})
                })
                .collect(),
            DiscordChoiceStyle::Select => vec![json!({"type":3,"custom_id":menu_id,
                "min_values":1,"max_values":1,"options":choices.iter().map(|choice|
                json!({"label":choice.label,"value":choice.id})).collect::<Vec<_>>()})],
        };
        let mut authorization =
            reqwest::header::HeaderValue::from_str(&format!("Bot {}", self.token))
                .map_err(|_| Error::Configuration)?;
        authorization.set_sensitive(true);
        let result = http::body_json(
            self.client
                .post(format!("{}/channels/{channel}/messages", self.api))
                .header(reqwest::header::AUTHORIZATION, authorization)
                .json(&json!({
                    "content": text,
                    "allowed_mentions": {"parse": [], "replied_user": false},
                    "message_reference": {
                        "message_id": message,
                        "channel_id": channel,
                        "fail_if_not_exists": true
                    },
                    "components": [{"type":1,"components":components}]
                })),
        )
        .await?;
        if id(&result["channel_id"]) != Some(channel.as_str()) {
            return Err(Error::Payload);
        }
        let post = id(&result["id"]).ok_or(Error::Payload)?;
        Ok(DiscordChoiceMenu {
            identity: self.connection_identity.clone(),
            origin: to.clone(),
            intent,
            guild: guild.clone(),
            channel: channel.clone(),
            post: post.into(),
            menu: menu_id.into(),
            style,
            choices: choices.iter().map(|c| c.id.into()).collect(),
        })
    }

    /// Acknowledge one admitted click privately, before slow host work. This
    /// does not claim, execute or persist a choice. Discord gives 3s to ACK.
    pub async fn acknowledge_choice(
        &self,
        menu: &DiscordChoiceMenu,
        event: ComponentInteraction,
        text: &str,
        policy: &AccessPolicy<'_>,
    ) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.connection_identity, &event.identity) {
            return Err(Error::WrongDestination);
        }
        if Instant::now() >= event.deadline {
            return Err(Error::TurnClosed);
        }
        if menu.authorized_choice(&event, policy).is_none() {
            return Err(Error::Authentication);
        }
        check_text(text, 2000)?;
        let remaining = event.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::TurnClosed);
        }
        http::checked(self.client.post(format!("{}/interactions/{}/{}/callback",self.api,event.id,event.token))
            .timeout(remaining).json(&json!({"type":4,"data":{"content":text,"flags":64,"allowed_mentions":{"parse":[]}}}))).await?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/discord/choices.rs"]
mod tests;
