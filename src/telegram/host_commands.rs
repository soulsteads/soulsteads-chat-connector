//! Command menu wire encoding for a host-owned reconciliation loop.
use super::{BotApiError, BotCommandMenu};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub enum BotCommandScope {
    Chat(i64),
    AllPrivateChats,
    Default,
}

#[derive(Clone, Copy)]
pub struct BotCommandSource<'a> {
    pub scope: BotCommandScope,
    pub language: Option<&'a str>,
}

impl BotCommandSource<'_> {
    fn encode(self) -> Value {
        let scope = match self.scope {
            BotCommandScope::Chat(chat) => json!({"type":"chat","chat_id":chat}),
            BotCommandScope::AllPrivateChats => json!({"type":"all_private_chats"}),
            BotCommandScope::Default => json!({"type":"default"}),
        };
        let mut body = json!({"scope":scope});
        if let Some(language) = self.language {
            body["language_code"] = json!(language);
        }
        body
    }
}

pub struct BotCommand<'a> {
    pub name: &'a str,
    pub description: &'a str,
}

fn encode_commands(commands: &[BotCommand<'_>]) -> Vec<Value> {
    commands
        .iter()
        .map(|command| json!({"command":command.name,"description":command.description}))
        .collect()
}

/// Provider read-back. A nonempty list with unrecognized fields is still
/// nonempty, and cannot be mistaken for an exact match or an empty scope.
pub struct BotCommandList(Vec<Value>);

impl BotCommandList {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn matches(&self, expected: &[BotCommand<'_>]) -> bool {
        self.0 == encode_commands(expected)
    }
}

impl BotCommandMenu<'_> {
    pub async fn read(&self, source: BotCommandSource<'_>) -> Result<BotCommandList, BotApiError> {
        match self.get_commands(&source.encode()).await? {
            Value::Array(items) => Ok(BotCommandList(items)),
            _ => Err(BotApiError::Malformed),
        }
    }

    pub async fn write(
        &self,
        source: BotCommandSource<'_>,
        commands: &[BotCommand<'_>],
    ) -> Result<(), BotApiError> {
        let mut body = source.encode();
        body["commands"] = Value::Array(encode_commands(commands));
        self.set_commands(&body).await
    }
}
