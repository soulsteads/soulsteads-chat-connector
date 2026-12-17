//! Native Teams discovery and a separate, private targeted command route.
use super::{TEXT_LIMIT, Teams, TeamsSigningKeys, at};
use crate::{
    ChatContext, Destination, Error, Message, Provider, Receipt,
    access::{AccessPolicy, Interaction},
    check_text,
    commands::{CommandCatalog, ParsedCommand},
    http,
};
use serde::Serialize;
use serde_json::{Value, json};

/// Supported native discovery surfaces. A personal bot chat can instead use the
/// host's ordinary text command path; meeting-specific routes are not assumed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TeamsSlashScope {
    Team,
    GroupChat,
}

/// An opt-in set of slash commands for the same Teams installation at build
/// time (manifest) and at runtime (targeted activity intake).
#[derive(Clone, Debug)]
pub struct TeamsSlashCommands<'a> {
    catalog: CommandCatalog<'a>,
    scopes: Vec<TeamsSlashScope>,
}

/// Fields to merge into the matching existing `bots[]` entry. The app installs
/// the manifest, preserves its other command lists, and enables matching bot
/// scopes. This type never changes any external configuration.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamsSlashManifest<'a> {
    supports_targeted_messages: bool,
    command_lists: [SlashList<'a>; 1],
}

#[derive(Serialize)]
struct SlashList<'a> {
    scopes: &'a [TeamsSlashScope],
    triggers: [&'static str; 1],
    commands: Vec<SlashEntry<'a>>,
}

#[derive(Serialize)]
struct SlashEntry<'a> {
    title: &'a str,
    description: &'a str,
}

impl<'a> TeamsSlashCommands<'a> {
    /// Microsoft permits at most 12 entries per list. Shared catalog metadata
    /// is already within its title and description bounds.
    pub fn new(catalog: CommandCatalog<'a>, scopes: &[TeamsSlashScope]) -> Result<Self, Error> {
        if scopes.is_empty()
            || scopes.len() > 2
            || scopes
                .iter()
                .enumerate()
                .any(|(i, scope)| scopes[..i].contains(scope))
            || !(1..=12).contains(&catalog.entries().len())
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            catalog,
            scopes: scopes.to_vec(),
        })
    }

    pub fn manifest(&self) -> TeamsSlashManifest<'_> {
        TeamsSlashManifest {
            supports_targeted_messages: true,
            command_lists: [SlashList {
                scopes: &self.scopes,
                triggers: ["slash"],
                commands: self
                    .catalog
                    .entries()
                    .iter()
                    .map(|entry| SlashEntry {
                        title: entry.name,
                        description: entry.description,
                    })
                    .collect(),
            }],
        }
    }
}

/// A private command from authenticated Teams targeted text. It is deliberately
/// not convertible to a regular chat message, so it cannot use a public reply,
/// typing, or tool-activity path. The app deduplicates by installation/event ID.
pub struct TeamsSlashInvocation<'a> {
    origin: Message,
    wire_conversation: String,
    name: &'a str,
    arguments: String,
}

impl TeamsSlashInvocation<'_> {
    pub fn name(&self) -> &str {
        self.name
    }
    pub fn arguments(&self) -> &str {
        &self.arguments
    }
    pub fn sender_id(&self) -> &str {
        self.origin.sender_id()
    }
    pub fn conversation_id(&self) -> &str {
        self.origin.conversation_id()
    }
    pub fn event_id(&self) -> &str {
        self.origin.event_id()
    }
    pub fn context(&self) -> ChatContext<'_> {
        self.origin.context()
    }
}

impl Teams {
    /// Authenticate and admit a named command on the explicitly targeted route.
    /// A targeted user can type the same text manually, so this is not proof
    /// they selected a composer item. The command policy is required either way.
    pub fn ingest_slash<'a>(
        &self,
        keys: &TeamsSigningKeys,
        authorization: &str,
        body: &[u8],
        commands: &TeamsSlashCommands<'a>,
        policy: &AccessPolicy<'_>,
    ) -> Result<Option<TeamsSlashInvocation<'a>>, Error> {
        let activity = self.authenticated(keys, authorization, body)?;
        self.admit_targeted_slash(&activity, commands, policy)
    }

    fn admit_targeted_slash<'a>(
        &self,
        activity: &Value,
        commands: &TeamsSlashCommands<'a>,
        policy: &AccessPolicy<'_>,
    ) -> Result<Option<TeamsSlashInvocation<'a>>, Error> {
        if self.bearer.is_none() {
            return Err(Error::Authentication);
        }
        let recipient = &activity["recipient"];
        if activity["type"] != "message"
            || recipient["isTargeted"].as_bool() != Some(true)
            || !activity["value"].is_null()
            || activity.get("attachments").is_some_and(|value| {
                !value.is_null() && !value.as_array().is_some_and(Vec::is_empty)
            })
        {
            return Ok(None);
        }
        let actor = at(&activity["from"], "id")?;
        if actor == self.bot || activity["from"]["role"] == "bot" {
            return Ok(None);
        }

        let raw = &activity["conversation"];
        let wire_conversation = at(raw, "id")?;
        let fields = &activity["channelData"];
        // Unknown group/meeting variants cannot select a broader scope.
        if !fields["meeting"].is_null() {
            return Ok(None);
        }
        let (scope, conversation) = match raw["conversationType"].as_str() {
            Some("channel") => (TeamsSlashScope::Team, at(&fields["channel"], "id")?),
            Some("groupChat") => (TeamsSlashScope::GroupChat, at(&fields["chat"], "id")?),
            _ => return Ok(None),
        };
        if !commands.scopes.contains(&scope) {
            return Ok(None);
        }
        let event_id = at(activity, "id")?;
        // For user-typed messages, Teams includes replyChain.id on both levels.
        // A message whose activity ID is the root ID is itself a main-chat post.
        // Fail closed when legacy reply metadata contradicts a main-chat route.
        let chain = &fields["replyChain"];
        let thread = if chain.is_null() {
            if !activity["replyToId"].is_null() || wire_conversation.contains(';') {
                return Err(Error::Unsupported);
            }
            None
        } else {
            let root = at(chain, "id")?;
            if root == event_id {
                if !activity["replyToId"].is_null() {
                    return Err(Error::Unsupported);
                }
                None
            } else {
                Some(root)
            }
        };

        let text = activity["text"].as_str().ok_or(Error::Payload)?;
        check_text(text, TEXT_LIMIT)?;
        // Teams inserts a bare command title. Use the existing single-line
        // catalog lexer for both that form and optional literal leading slash.
        let parsed_text = if text.starts_with('/') {
            std::borrow::Cow::Borrowed(text)
        } else {
            std::borrow::Cow::Owned(format!("/{text}"))
        };
        let ParsedCommand::Matched(command) = commands.catalog.parse(&parsed_text, None) else {
            return Ok(None);
        };

        let origin = Message {
            provider: Provider::Teams,
            event_id: event_id.into(),
            sender_id: actor.into(),
            conversation_id: conversation.into(),
            thread_id: thread.map(str::to_owned),
            text: text.into(),
            destination: Box::new(Destination::Teams {
                connector: self.binding.clone(),
                legacy_route: false,
            }),
        };
        if !policy.allows(&origin, Interaction::Command) {
            return Ok(None);
        }
        Ok(Some(TeamsSlashInvocation {
            origin,
            wire_conversation: wire_conversation.into(),
            name: command.command.name,
            arguments: command.arguments.into(),
        }))
    }

    /// Post only to the private targeted surface, referencing the original
    /// prompt. A failed/uncertain send never retries as public or switches
    /// conversations. The sender and destination are taken from the opaque handle.
    pub async fn reply_to_slash(
        &self,
        to: &TeamsSlashInvocation<'_>,
        text: &str,
    ) -> Result<Receipt, Error> {
        self.route(&to.origin)?;
        let bearer = self.bearer.as_ref().ok_or(Error::Authentication)?;
        let bearer = bearer.read().map_err(|_| Error::Transport)?.clone();
        check_text(text, TEXT_LIMIT)?;
        let mut url = self.service.clone();
        url.path_segments_mut()
            .map_err(|_| Error::Configuration)?
            .pop_if_empty()
            .extend([
                "v3",
                "conversations",
                to.wire_conversation.as_str(),
                "activities",
            ]);
        url.query_pairs_mut()
            .append_pair("isTargetedActivity", "true");
        let req = self
            .client
            .post(url)
            .header(reqwest::header::AUTHORIZATION, bearer)
            .json(&json!({
                "type": "message",
                "channelId": "msteams",
                "textFormat": "plain",
                "text": text,
                "from": { "id": self.bot },
                "recipient": { "id": to.sender_id() },
                "conversation": { "id": to.wire_conversation },
                "entities": [{ "type": "targetedMessageInfo", "messageId": to.event_id() }]
            }));
        let result = http::body_json(req).await?;
        Ok(Receipt {
            message_id: at(&result, "id")?.into(),
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/teams/slash.rs"]
mod tests;
