//! Static choices using stable Matrix annotations (not composer slash menus).
use super::{Batch, Matrix, endpoint, id};
use crate::{
    Destination, Error, Message,
    access::{AccessPolicy, Interaction},
    http,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// A clickable stock emoji key. No arbitrary relation keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixChoiceKey {
    One,
    Two,
    Three,
    Four,
    Five,
    Check,
    Cross,
}

impl MatrixChoiceKey {
    fn emoji(self) -> &'static str {
        match self {
            Self::One => "1️⃣",
            Self::Two => "2️⃣",
            Self::Three => "3️⃣",
            Self::Four => "4️⃣",
            Self::Five => "5️⃣",
            Self::Check => "✅",
            Self::Cross => "❌",
        }
    }
}

/// A visible choice label and the stock emoji the actor should click.
#[derive(Clone, Copy, Debug)]
pub struct MatrixChoice<'a> {
    pub key: MatrixChoiceKey,
    pub label: &'a str,
}

/// A sent prompt, scoped to its original actor, room, and connector.
pub struct MatrixChoiceMenu {
    connector: Arc<()>,
    room: String,
    actor: String,
    prompt_event_id: String,
    choices: Vec<MatrixChoiceKey>,
    failed_seeds: Vec<(MatrixChoiceKey, Error)>,
}

impl MatrixChoiceMenu {
    pub fn prompt_event_id(&self) -> &str {
        &self.prompt_event_id
    }

    /// Keys that could not be confirmed by the homeserver. The prompt has
    /// already been delivered, so do not blindly retry this interaction.
    pub fn failed_seeds(&self) -> &[(MatrixChoiceKey, Error)] {
        &self.failed_seeds
    }

    pub(super) fn belongs_to(&self, matrix: &Matrix) -> bool {
        Arc::ptr_eq(&self.connector, &matrix.connector)
    }
}

/// Observed native reaction; not an authorization to run an action.
#[derive(Debug, Eq, PartialEq)]
pub struct MatrixChoiceSelection {
    pub event_id: String,
    pub room_id: String,
    pub actor_id: String,
    pub prompt_event_id: String,
    pub key: MatrixChoiceKey,
}

/// Opt-in sync result. Checkpoint only after handling ordinary messages,
/// selections, and any room gaps. The host owns action permissions, expiry,
/// cross-sync deduplication, and single-use policy.
#[derive(Debug)]
pub struct MatrixChoiceSync {
    pub batch: Batch,
    pub selections: Vec<MatrixChoiceSelection>,
}

/// The semantic value of a known approval reaction, not an executed decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixApprovalDecision {
    Approve,
    Deny,
}

/// An outstanding approval prompt from the current connector instance.
pub struct MatrixApprovalMenu {
    menu: MatrixChoiceMenu,
    origin: Message,
}

impl MatrixApprovalMenu {
    pub fn prompt_event_id(&self) -> &str {
        self.menu.prompt_event_id()
    }

    pub fn failed_seeds(&self) -> &[(MatrixChoiceKey, Error)] {
        self.menu.failed_seeds()
    }
}

/// Verified reaction-add candidate. The caller must atomically claim the
/// pending approval at most once, check expiry, and deduplicate deliveries.
pub struct MatrixApprovalSelection {
    event_id: String,
    prompt_event_id: String,
    original: Message,
    decision: MatrixApprovalDecision,
}

impl MatrixApprovalSelection {
    pub fn event_id(&self) -> &str {
        &self.event_id
    }

    pub fn prompt_event_id(&self) -> &str {
        &self.prompt_event_id
    }

    /// Original actor, room, inbound event, and exact thread this prompt used.
    pub fn original_message(&self) -> &Message {
        &self.original
    }

    /// Recheck current Approval policy immediately before the host claims a
    /// pending approval. This neither claims the prompt nor executes anything.
    pub fn authorized_decision(&self, policy: &AccessPolicy<'_>) -> Option<MatrixApprovalDecision> {
        policy
            .allows(&self.original, Interaction::Approval)
            .then_some(self.decision)
    }
}

/// Approval intake remains separate from messages and command parsing.
pub struct MatrixApprovalSync {
    pub batch: Batch,
    pub selections: Vec<MatrixApprovalSelection>,
}

impl Matrix {
    /// Offer an approval to the exact original actor in their room/thread.
    /// A positive Approval grant is required; Command or Text grants do not
    /// authorize publication. This method never claims or executes a decision.
    pub async fn reply_with_approval_reactions(
        &self,
        to: &Message,
        text: &str,
        policy: &AccessPolicy<'_>,
    ) -> Result<MatrixApprovalMenu, Error> {
        if !policy.allows(to, Interaction::Approval) {
            return Err(Error::Authentication);
        }
        let menu = self
            .reply_with_choices(
                to,
                text,
                &[
                    MatrixChoice {
                        key: MatrixChoiceKey::Check,
                        label: "Approve",
                    },
                    MatrixChoice {
                        key: MatrixChoiceKey::Cross,
                        label: "Deny",
                    },
                ],
            )
            .await?;
        Ok(MatrixApprovalMenu {
            menu,
            origin: to.clone(),
        })
    }

    /// Return only authorized additions of ✅ or ❌ to an active menu. No
    /// decision is consumed. Conflicting additions in one batch are discarded.
    /// Host code owns claim/expiry and checks the current
    /// policy again before acting. Checkpoint only after handling both streams.
    pub async fn sync_with_approval_reactions(
        &self,
        since: Option<&str>,
        menus: &[&MatrixApprovalMenu],
        policy: &AccessPolicy<'_>,
    ) -> Result<MatrixApprovalSync, Error> {
        if menus.len() > 64 {
            return Err(Error::Configuration);
        }
        if menus.iter().any(|menu| !menu.menu.belongs_to(self)) {
            return Err(Error::WrongDestination);
        }
        let allowed: Vec<_> = menus
            .iter()
            .copied()
            .filter(|menu| policy.allows(&menu.origin, Interaction::Approval))
            .collect();
        let active: Vec<_> = allowed.iter().map(|menu| &menu.menu).collect();
        let result = self.sync_with_choices(since, &active).await?;
        let mut votes = HashMap::new();
        for event in &result.selections {
            let bit = match event.key {
                MatrixChoiceKey::Check => 1,
                MatrixChoiceKey::Cross => 2,
                _ => continue,
            };
            let scope = (
                event.room_id.as_str(),
                event.actor_id.as_str(),
                event.prompt_event_id.as_str(),
            );
            *votes.entry(scope).or_insert(0) |= bit;
        }
        let mut seen = HashSet::new();
        let selections = result
            .selections
            .iter()
            .filter_map(|event| {
                let scope = (
                    event.room_id.as_str(),
                    event.actor_id.as_str(),
                    event.prompt_event_id.as_str(),
                );
                if votes.get(&scope) == Some(&3) || !seen.insert(event.event_id.as_str()) {
                    return None;
                }
                let origin = &allowed
                    .iter()
                    .find(|menu| {
                        menu.menu.prompt_event_id() == event.prompt_event_id
                            && menu.origin.conversation_id() == event.room_id
                            && menu.origin.sender_id() == event.actor_id
                    })?
                    .origin;
                let decision = match event.key {
                    MatrixChoiceKey::Check => MatrixApprovalDecision::Approve,
                    MatrixChoiceKey::Cross => MatrixApprovalDecision::Deny,
                    _ => return None,
                };
                Some(MatrixApprovalSelection {
                    event_id: event.event_id.clone(),
                    prompt_event_id: event.prompt_event_id.clone(),
                    original: origin.clone(),
                    decision,
                })
            })
            .collect();
        Ok(MatrixApprovalSync {
            batch: result.batch,
            selections,
        })
    }

    /// Reply in the original room/thread with numbered labels and seed one
    /// native reaction per choice. No arbitrary command execution or approval.
    /// Menu text plus generated labels must fit the ordinary reply limit.
    pub async fn reply_with_choices(
        &self,
        to: &Message,
        text: &str,
        choices: &[MatrixChoice<'_>],
    ) -> Result<MatrixChoiceMenu, Error> {
        let room = match to.destination.as_ref() {
            Destination::Matrix {
                connector, room, ..
            } if Arc::ptr_eq(connector, &self.connector) => room,
            _ => return Err(Error::WrongDestination),
        };
        crate::check_text(text, 4000)?;
        if !(1..=5).contains(&choices.len()) {
            return Err(Error::Configuration);
        }
        let mut keys = Vec::with_capacity(choices.len());
        let mut prompt = format!("{text}\n\nChoose a reaction:");
        for choice in choices {
            if keys.contains(&choice.key)
                || choice.label.trim().is_empty()
                || choice.label.trim() != choice.label
                || choice.label.len() > 120
                || choice.label.chars().any(char::is_control)
            {
                return Err(Error::Configuration);
            }
            keys.push(choice.key);
            prompt.push('\n');
            prompt.push_str(choice.key.emoji());
            prompt.push(' ');
            prompt.push_str(choice.label);
        }
        let receipt = self.send_reply(to, &prompt, None).await?;
        let mut menu = MatrixChoiceMenu {
            connector: self.connector.clone(),
            room: room.to_owned(),
            actor: to.sender_id().to_owned(),
            prompt_event_id: receipt.message_id,
            choices: keys,
            failed_seeds: vec![],
        };
        for key in &menu.choices {
            if let Err(error) = self.seed_choice(room, &menu.prompt_event_id, *key).await {
                menu.failed_seeds.push((*key, error));
            }
        }
        Ok(menu)
    }

    async fn seed_choice(
        &self,
        room: &str,
        prompt: &str,
        key: MatrixChoiceKey,
    ) -> Result<(), Error> {
        if self.encrypted(room).await? {
            return Err(Error::ProviderRejected);
        }
        let transaction = uuid::Uuid::new_v4().to_string();
        let response = http::body_json(
            self.client
                .put(endpoint(
                    &self.base,
                    &["rooms", room, "send", "m.reaction", &transaction],
                )?)
                .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
                .json(&json!({"m.relates_to": {
                    "rel_type": "m.annotation",
                    "event_id": prompt,
                    "key": key.emoji()
                }})),
        )
        .await?;
        id(&response["event_id"], '$').ok_or(Error::Payload)?;
        Ok(())
    }

    pub(super) fn choice(
        &self,
        room: &str,
        event: &Value,
        menus: &[&MatrixChoiceMenu],
    ) -> Option<MatrixChoiceSelection> {
        if event["type"] != "m.reaction" || !event["unsigned"]["redacted_because"].is_null() {
            return None;
        }
        let actor = id(&event["sender"], '@')?;
        if actor == self.user_id {
            return None;
        }
        let event_id = id(&event["event_id"], '$')?;
        let relation = &event["content"]["m.relates_to"];
        if relation["rel_type"] != "m.annotation" {
            return None;
        }
        let prompt = id(&relation["event_id"], '$')?;
        let selected = relation["key"].as_str()?;
        let menu = menus.iter().find(|menu| {
            room == menu.room && actor == menu.actor && prompt == menu.prompt_event_id
        })?;
        let key = menu
            .choices
            .iter()
            .copied()
            .find(|key| key.emoji() == selected)?;
        Some(MatrixChoiceSelection {
            event_id: event_id.into(),
            room_id: room.into(),
            actor_id: actor.into(),
            prompt_event_id: prompt.into(),
            key,
        })
    }
}
