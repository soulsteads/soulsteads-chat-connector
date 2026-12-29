//! Explicit, guild-scoped Discord application command registration.
use super::{Discord, id, valid_id};
use crate::{Error, commands::CommandCatalog, http};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde_json::{Value, json};

/// Authenticated connector events; nothing is executed by receiving them.
#[non_exhaustive]
pub enum GatewayEvent {
    Message(crate::Message),
    ApplicationCommand(ApplicationCommand),
    ComponentInteraction(super::ComponentInteraction),
    ApprovalReaction(super::DiscordApprovalReaction),
}

/// A slash command from the opted-in guild. Deliberately not Clone or Debug:
/// its one-shot callback token must not be exposed. Check guild, physical
/// channel, actor, and registered command ID before acting.
pub struct ApplicationCommand {
    id: String,
    token: String,
    command_id: String,
    name: String,
    actor_id: String,
    guild_id: String,
    channel_id: String,
    deadline: tokio::time::Instant,
    identity: std::sync::Arc<()>,
}
impl ApplicationCommand {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn command_id(&self) -> &str {
        &self.command_id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn actor_id(&self) -> &str {
        &self.actor_id
    }
    pub fn guild_id(&self) -> &str {
        &self.guild_id
    }
    /// Physical Discord channel; threads have their own channel ID.
    pub fn channel_id(&self) -> &str {
        &self.channel_id
    }
}
pub(super) fn parse(
    data: &serde_json::Value,
    app: &str,
    guild: &str,
    identity: &std::sync::Arc<()>,
) -> Option<ApplicationCommand> {
    if data["type"] != 2
        || data["data"]["type"] != 1
        || id(&data["application_id"]) != Some(app)
        || id(&data["guild_id"]) != Some(guild)
        || data["member"]["user"]["bot"] == true
        || !(data["data"]["options"].is_null()
            || data["data"]["options"]
                .as_array()
                .is_some_and(Vec::is_empty))
    {
        return None;
    }
    let token = data["token"].as_str().filter(|t| {
        !t.is_empty()
            && t.len() <= 256
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    })?;
    let name = data["data"]["name"].as_str().filter(|name| {
        !name.is_empty()
            && name.len() <= 32
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })?;
    // Discord can supply the physical channel as a partial channel
    // object, the legacy flat ID, or both. Never pick between live values
    // that disagree, and do not fall back when a supplied ID is malformed.
    let legacy = match &data["channel_id"] {
        Value::Null => None,
        value => Some(id(value)?),
    };
    let channel = match &data["channel"] {
        Value::Null => None,
        object => Some(id(&object["id"])?),
    };
    if let (Some(legacy), Some(channel)) = (legacy, channel)
        && legacy != channel
    {
        return None;
    }
    Some(ApplicationCommand {
        id: id(&data["id"])?.into(),
        token: token.into(),
        command_id: id(&data["data"]["id"])?.into(),
        name: name.into(),
        actor_id: id(&data["member"]["user"]["id"])?.into(),
        guild_id: guild.into(),
        channel_id: channel.or(legacy)?.into(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_millis(2500),
        identity: identity.clone(),
    })
}

/// Render one caller-owned guild chat-input command. This only builds JSON.
pub fn guild_command_definition(catalog: &CommandCatalog<'_>, name: &str) -> Result<Value, Error> {
    let command = catalog.get(name).ok_or(Error::Configuration)?;
    Ok(json!({"type":1,"name":command.name,"description":command.description}))
}

/// Read back an argument-free guild command matching the requested scope.
/// Names or IDs from another application, guild, or command type do not match.
pub fn guild_command_registration_id<'a>(
    result: &'a Value,
    application: &str,
    guild: &str,
    name: &str,
) -> Option<&'a str> {
    if result["type"] != 1
        || result["name"] != name
        || id(&result["application_id"]) != Some(application)
        || id(&result["guild_id"]) != Some(guild)
        || !(result["options"].is_null() || result["options"].as_array().is_some_and(Vec::is_empty))
    {
        return None;
    }
    id(&result["id"])
}

impl Discord {
    /// Send a one-shot private reply to an admitted command. This takes
    /// ownership of the event and never retries. Send promptly: the local
    /// 2.5s budget leaves a margin for Discord's 3s receiver deadline.
    pub async fn acknowledge_guild_command(
        &self,
        command: ApplicationCommand,
        text: &str,
    ) -> Result<(), Error> {
        if !std::sync::Arc::ptr_eq(&self.connection_identity, &command.identity) {
            return Err(Error::WrongDestination);
        }
        crate::check_text(text, 2000)?;
        if tokio::time::Instant::now() >= command.deadline {
            return Err(Error::TurnClosed);
        }
        let remaining = command
            .deadline
            .saturating_duration_since(tokio::time::Instant::now());
        http::checked(self.client.post(format!("{}/interactions/{}/{}/callback", self.api, command.id, command.token))
            .timeout(remaining)
            .json(&json!({"type":4,"data":{"content":text,"flags":64,"allowed_mentions":{"parse":[]}}}))).await?;
        Ok(())
    }

    /// Register one known slash command in a specified guild. Discord updates
    /// an existing slash command with this name, but leaves other commands
    /// unchanged. No global registration or deletion is performed.
    ///
    /// Pass the configured guild ID, never an ID supplied in a user message.
    /// Registration is discoverability only. A host must separately consume
    /// authenticated interactions, authorize them and acknowledge them in time.
    /// Returns the ID of the created or updated application command.
    pub async fn register_guild_command(
        &self,
        guild_id: &str,
        catalog: &CommandCatalog<'_>,
        name: &str,
    ) -> Result<String, Error> {
        if !valid_id(guild_id) {
            return Err(Error::Configuration);
        }
        let definition = guild_command_definition(catalog, name)?;
        let mut auth = HeaderValue::from_str(&format!("Bot {}", self.token))
            .map_err(|_| Error::Configuration)?;
        auth.set_sensitive(true);
        let result = http::body_json(
            self.client
                .post(format!(
                    "{}/applications/{}/guilds/{guild_id}/commands",
                    self.api, self.bot_id,
                ))
                .header(AUTHORIZATION, auth)
                .json(&definition),
        )
        .await?;
        guild_command_registration_id(&result, &self.bot_id, guild_id, name)
            .map(str::to_owned)
            .ok_or(Error::Payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{commands::CommandSpec, test_support::server};

    #[tokio::test]
    async fn only_registers_known_command_in_explicit_guild() {
        const BOT: &str = "555555555555555555";
        const GUILD: &str = "666666666666666666";
        const COMMAND: &str = "777777777777777777";
        let (origin, calls) = server(vec![(
            201,
            "",
            json!({
                "id": COMMAND, "application_id":BOT, "guild_id":GUILD,
                "type":1, "name":"reasoning"
            })
            .to_string(),
        )]);
        let mut discord = Discord::new("fixture-only", BOT).unwrap();
        discord.api = format!("{origin}/api/v10");
        let entries = [CommandSpec {
            name: "reasoning",
            description: "Choose a response depth",
        }];
        let catalog = CommandCatalog::new(&entries).unwrap();
        assert_eq!(
            discord
                .register_guild_command("../global", &catalog, "reasoning")
                .await,
            Err(Error::Configuration),
        );
        assert_eq!(
            discord
                .register_guild_command(GUILD, &catalog, "unknown")
                .await,
            Err(Error::Configuration),
        );
        assert!(calls.try_recv().is_err());
        assert_eq!(
            discord
                .register_guild_command(GUILD, &catalog, "reasoning")
                .await,
            Ok(COMMAND.into()),
        );
        let call = calls.recv().unwrap();
        assert_eq!(
            call.request.trim(),
            format!("POST /api/v10/applications/{BOT}/guilds/{GUILD}/commands HTTP/1.1")
        );
        assert!(
            call.headers
                .iter()
                .any(|header| header.eq_ignore_ascii_case("authorization: Bot fixture-only"))
        );
        assert_eq!(
            call.body,
            json!({"type":1,"name":"reasoning","description":"Choose a response depth"})
        );
        assert!(calls.try_recv().is_err());
    }
}
