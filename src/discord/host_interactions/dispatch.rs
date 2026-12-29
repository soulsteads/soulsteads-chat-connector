//! Wire-only decoding for native commands and interactive message components.
use super::{HostInteractionTransport, message_is_private, select_field, valid_interaction_token};
use crate::discord::id;
use serde_json::Value;

const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;

/// Wire facts only: no installation, user, age, replay, or picker permission
/// has been checked. Do not log the callback token.
pub struct HostInteraction {
    pub id: u64,
    pub published_at_ms: i64,
    pub application_id: String,
    pub guild_id: String,
    pub channel_id: String,
    pub user_id: String,
    pub user_is_bot: bool,
    pub kind: HostInteractionKind,
    token: String,
}

pub enum HostInteractionKind {
    Command(HostSlashCommand),
    StringSelect(HostStringSelect),
    Button(HostButton),
}

/// An argument-free chat-input command. The registration guild remains
/// independent of the outer occurrence guild.
pub struct HostSlashCommand {
    pub command_id: String,
    pub name: String,
    pub registration_guild: Option<String>,
}

pub struct HostStringSelect {
    pub custom_id: String,
    pub value: String,
    pub message_id: String,
    pub message_channel_id: String,
    pub message_is_private: bool,
}

pub struct HostButton {
    pub custom_id: String,
    pub message_id: String,
    pub message_channel_id: String,
    pub message_is_private: bool,
}

impl HostInteraction {
    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn command(&self) -> Option<&HostSlashCommand> {
        match &self.kind {
            HostInteractionKind::Command(command) => Some(command),
            _ => None,
        }
    }

    /// Verify the invocation, registration guild, application and exact
    /// installed command ID. Hosts still decide whether the actor and
    /// physical conversation may use this registered command.
    pub fn matches_registration(&self, application: &str, guild: &str, command: &str) -> bool {
        self.application_id == application
            && self.guild_id == guild
            && self.command().is_some_and(|invocation| {
                invocation.registration_guild.as_deref() == Some(guild)
                    && invocation.command_id == command
            })
    }

    pub fn string_select(&self) -> Option<&HostStringSelect> {
        match &self.kind {
            HostInteractionKind::StringSelect(select) => Some(select),
            _ => None,
        }
    }

    pub fn button(&self) -> Option<&HostButton> {
        match &self.kind {
            HostInteractionKind::Button(button) => Some(button),
            _ => None,
        }
    }
}

impl HostInteractionTransport {
    pub fn decode_dispatch(packet: &Value) -> Option<HostInteraction> {
        if packet["op"] != 0 || packet["t"] != "INTERACTION_CREATE" {
            return None;
        }
        let data = &packet["d"];
        let details = &data["data"];
        let user = &data["member"]["user"];
        let kind = match data["type"].as_u64()? {
            2 if details["type"] == 1
                && (details["options"].is_null()
                    || details["options"].as_array().is_some_and(Vec::is_empty)) =>
            {
                HostInteractionKind::Command(HostSlashCommand {
                    command_id: id(&details["id"])?.to_owned(),
                    name: details["name"].as_str()?.to_owned(),
                    registration_guild: id(&details["guild_id"]).map(str::to_owned),
                })
            }
            3 if details["component_type"] == 3 => {
                let [value] = details["values"].as_array()?.as_slice() else {
                    return None;
                };
                let message = &data["message"];
                HostInteractionKind::StringSelect(HostStringSelect {
                    custom_id: details["custom_id"].as_str()?.to_owned(),
                    value: value
                        .as_str()
                        .filter(|value| select_field(value))?
                        .to_owned(),
                    message_id: id(&message["id"])?.to_owned(),
                    message_channel_id: id(&message["channel_id"])?.to_owned(),
                    message_is_private: message_is_private(message),
                })
            }
            3 if details["component_type"] == 2 && details["values"].is_null() => {
                let message = &data["message"];
                HostInteractionKind::Button(HostButton {
                    custom_id: details["custom_id"]
                        .as_str()
                        .filter(|value| select_field(value))?
                        .to_owned(),
                    message_id: id(&message["id"])?.to_owned(),
                    message_channel_id: id(&message["channel_id"])?.to_owned(),
                    message_is_private: message_is_private(message),
                })
            }
            _ => return None,
        };
        let id_number: u64 = id(&data["id"])?.parse().ok()?;
        Some(HostInteraction {
            id: id_number,
            published_at_ms: (id_number >> 22) as i64 + DISCORD_EPOCH_MS,
            application_id: id(&data["application_id"])?.to_owned(),
            guild_id: id(&data["guild_id"])?.to_owned(),
            channel_id: physical_channel(data)?.to_owned(),
            user_id: id(&user["id"])?.to_owned(),
            user_is_bot: user["bot"] == true,
            kind,
            token: data["token"]
                .as_str()
                .filter(|token| valid_interaction_token(token))?
                .to_owned(),
        })
    }
}

fn physical_channel(data: &Value) -> Option<&str> {
    let flat = match &data["channel_id"] {
        Value::Null => None,
        value => Some(id(value)?),
    };
    let nested = match &data["channel"] {
        Value::Null => None,
        value => Some(id(&value["id"])?),
    };
    if let (Some(a), Some(b)) = (flat, nested)
        && a != b
    {
        return None;
    }
    flat.or(nested)
}
