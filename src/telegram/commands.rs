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
mod tests {
    use super::*;
    use crate::{commands::CommandSpec, test_support::server};

    #[tokio::test]
    async fn publishes_an_explicit_native_command_menu_only_when_called() {
        let (origin, calls) = server(vec![
            (200, "", r#"{"ok":true,"result":true}"#.into()),
            (200, "", r#"{"ok":true,"result":false}"#.into()),
        ]);
        let mut telegram = Telegram::new("123:fixture").unwrap();
        telegram.origin = origin;
        let commands = [CommandSpec {
            name: "reasoning",
            description: "Adjust reasoning effort",
        }];
        let catalog = CommandCatalog::new(&commands).unwrap();
        assert_eq!(
            telegram
                .register_commands(&catalog, TelegramCommandScope::Chat(0))
                .await,
            Err(Error::Configuration)
        );
        assert!(calls.try_recv().is_err());

        telegram
            .register_commands(&catalog, TelegramCommandScope::Chat(-1005))
            .await
            .unwrap();
        let first = calls.recv().unwrap();
        assert!(
            first
                .request
                .starts_with("POST /bot123:fixture/setMyCommands ")
        );
        assert_eq!(
            first.body,
            json!({
                "commands": [{"command": "reasoning", "description": "Adjust reasoning effort"}],
                "scope": {"type": "chat", "chat_id": -1005}
            })
        );

        assert_eq!(
            telegram
                .register_commands(&catalog, TelegramCommandScope::AllPrivateChats)
                .await,
            Err(Error::ProviderRejected)
        );
        let second = calls.recv().unwrap();
        assert_eq!(second.body["scope"], json!({"type": "all_private_chats"}));
        assert_eq!(second.body["commands"], first.body["commands"]);
        assert!(calls.try_recv().is_err());
    }

    #[tokio::test]
    async fn registered_menu_command_still_requires_original_actor_and_topic() {
        use crate::{
            Provider, Reply,
            access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
            commands::ParsedCommand,
        };

        const CHAT: i64 = -1005;
        let message = |update_id, user, topic, text: &str| {
            json!({
                "update_id": update_id,
                "message": {
                    "message_id": update_id,
                    "chat": {"id": CHAT, "type":"supergroup", "is_forum":true},
                    "from": {"id": user, "is_bot":false},
                    "is_topic_message": true, "message_thread_id":topic,
                    "entities":[{"type":"bot_command","offset":0,"length":text.split_whitespace().next().unwrap().len()}],
                    "text": text
                }
            })
        };
        let (origin, calls) = server(vec![
            (200, "", json!({"ok":true,"result":true}).to_string()),
            (
                200,
                "",
                json!({"ok":true,"result":[
                    message(101, 9, 7, "/reasoning@Qa_bot high"),
                    message(102, 42, 8, "/reasoning@Qa_bot high"),
                    message(103, 42, 7, "/reasoning@Qa_bot high"),
                    message(104, 42, 7, "/reasoning@Other_bot high")
                ]})
                .to_string(),
            ),
            (
                200,
                "",
                json!({"ok":true,"result":{"message_id":109}}).to_string(),
            ),
        ]);

        let mut telegram = Telegram::new("123:fixture").unwrap();
        telegram.origin = origin;
        let entries = [CommandSpec {
            name: "reasoning",
            description: "Adjust reasoning effort",
        }];
        let catalog = CommandCatalog::new(&entries).unwrap();
        let rules = [AccessRule {
            provider: Provider::Telegram,
            conversation: "-1005",
            context: ContextScope::Thread("7"),
            sender: SenderScope::Exact("42"),
            interaction: Interaction::Command,
        }];
        let policy = AccessPolicy::new(&rules);

        telegram
            .register_commands(&catalog, TelegramCommandScope::Chat(CHAT))
            .await
            .unwrap();
        let register = calls.recv().unwrap();
        assert_eq!(
            register.body["scope"],
            json!({"type":"chat","chat_id":CHAT})
        );
        assert_eq!(register.body["commands"][0]["command"], "reasoning");

        let batch = telegram.poll(None, 0).await.unwrap();
        assert_eq!(batch.next_offset, Some(105));
        assert_eq!(
            calls.recv().unwrap().body["allowed_updates"],
            json!(["message"])
        );
        let admitted: Vec<_> = batch
            .messages
            .iter()
            .filter_map(|msg| match catalog.parse(msg.text(), Some("qa_bot")) {
                ParsedCommand::Matched(call) if policy.allows(msg, Interaction::Command) => {
                    Some((msg, call))
                }
                _ => None,
            })
            .collect();
        assert_eq!(admitted.len(), 1);
        let (msg, call) = &admitted[0];
        assert_eq!((call.command.name, call.arguments), ("reasoning", "high"));
        assert_eq!(msg.event_id(), "103");
        telegram.reply(msg, "Effort set to high.").await.unwrap();
        let reply = calls.recv().unwrap();
        assert!(
            reply
                .request
                .starts_with("POST /bot123:fixture/sendMessage ")
        );
        assert_eq!(reply.body["chat_id"], CHAT);
        assert_eq!(reply.body["message_thread_id"], 7);
        assert_eq!(reply.body["reply_parameters"]["message_id"], 103);
        assert!(calls.try_recv().is_err());
    }
}
