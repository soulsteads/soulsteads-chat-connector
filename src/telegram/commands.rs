use super::Telegram;
use crate::{Error, commands::CommandCatalog, http};
use serde_json::{Value, json};

/// Native Telegram menu audience, configured by the host application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TelegramCommandScope {
    /// One operator-configured private chat, group, or supergroup ID.
    Chat(i64),
    /// Explicitly publish this menu to all private chats with this bot.
    AllPrivateChats,
}

impl Telegram {
    /// Replace the menu for an explicit Telegram scope. Registration is a
    /// provider write and says nothing about who may invoke the commands.
    /// Call deliberately with a host-configured scope, not IDs taken from
    /// an inbound user's command. Never retries an uncertain response.
    pub async fn register_commands(
        &self,
        catalog: &CommandCatalog<'_>,
        scope: TelegramCommandScope,
    ) -> Result<(), Error> {
        let scope = match scope {
            TelegramCommandScope::Chat(chat) if chat != 0 => {
                json!({"type": "chat", "chat_id": chat})
            }
            TelegramCommandScope::Chat(_) => return Err(Error::Configuration),
            TelegramCommandScope::AllPrivateChats => json!({"type": "all_private_chats"}),
        };
        let commands: Vec<Value> = catalog
            .entries()
            .iter()
            .map(|command| json!({"command": command.name, "description": command.description}))
            .collect();
        if commands.is_empty() {
            return Err(Error::Configuration);
        }
        let response = http::json(
            self.client
                .post(self.url("setMyCommands"))
                .json(&json!({"commands": commands, "scope": scope})),
        )
        .await?;
        match response["result"].as_bool() {
            Some(true) => Ok(()),
            Some(false) => Err(Error::ProviderRejected),
            None => Err(Error::Payload),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/telegram/commands.rs"]
mod tests;
