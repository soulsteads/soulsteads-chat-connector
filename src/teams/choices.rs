//! Explicit provider-bound Teams prompts; nothing is executed here.
use super::{ChatContext, Teams, TeamsSigningKeys, controls};
use crate::{
    Error, Message,
    access::{AccessPolicy, Interaction},
};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TeamsChoice<'a> {
    pub id: &'a str,
    pub label: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub enum TeamsMenu<'a> {
    Choices(&'a [TeamsChoice<'a>]),
    Approval,
}

#[derive(Debug, Eq, PartialEq)]
pub enum TeamsSelection {
    Choice(String),
    Approve,
    Deny,
}

pub struct TeamsPendingControl {
    origin: Message,
    post: String,
    correlation: String,
    choices: Option<Vec<(String, String)>>,
}

impl TeamsPendingControl {
    pub fn prompt_id(&self) -> &str {
        &self.post
    }
}

impl Teams {
    /// Send a static picker or approve/deny card in the original context.
    /// Requires the corresponding permission up front. Store only a confirmed
    /// receipt. If delivery returned without an ID, don't synthesize one and
    /// don't retry the potentially delivered prompt.
    pub async fn post_control(
        &self,
        to: &Message,
        title: &str,
        correlation_id: &str,
        menu: TeamsMenu<'_>,
        policy: &AccessPolicy<'_>,
    ) -> Result<TeamsPendingControl, Error> {
        self.route(to)?;
        let (grant, choices) = match menu {
            TeamsMenu::Choices(choices) => (Interaction::Command, Some(choices)),
            TeamsMenu::Approval => (Interaction::Approval, None),
        };
        if !policy.allows(to, grant) {
            return Err(Error::Authentication);
        }
        let rendered: Option<Vec<_>> = choices.map(|c| {
            c.iter()
                .map(|x| controls::TeamsCardChoice {
                    id: x.id,
                    label: x.label,
                })
                .collect()
        });
        let kind = rendered.as_deref().map_or(
            controls::TeamsCardMenu::Approval,
            controls::TeamsCardMenu::StaticChoices,
        );
        let attachment = controls::teams_card_attachment(title, correlation_id, kind)
            .ok_or(Error::Configuration)?;
        let receipt = self
            .send(
                to,
                json!({"type":"message","attachments":[attachment]}),
                None,
                false,
            )
            .await?
            .ok_or(Error::Payload)?;
        let mut origin = to.clone();
        origin.text.clear();
        Ok(TeamsPendingControl {
            origin,
            post: receipt.message_id,
            correlation: correlation_id.to_owned(),
            choices: choices.map(|c| c.iter().map(|x| (x.id.into(), x.label.into())).collect()),
        })
    }

    /// Verify a Teams card submit or native reaction, then match it to this
    /// exact pending prompt. Return a decision only; host owns expiry,
    /// deduplication, atomic consumption, and the action itself.
    pub fn admit_control(
        &self,
        keys: &TeamsSigningKeys,
        authorization: &str,
        body: &[u8],
        pending: &TeamsPendingControl,
        policy: &AccessPolicy<'_>,
    ) -> Result<Option<TeamsSelection>, Error> {
        let activity = self.authenticated(keys, authorization, body)?;
        self.match_control(&activity, pending, policy)
    }

    /// Use only from the dedicated local simulator route. Production
    /// connectors cannot admit a selection through this entry point.
    #[cfg(feature = "teams-playground")]
    pub fn admit_playground_control(
        &self,
        body: &[u8],
        pending: &TeamsPendingControl,
        policy: &AccessPolicy<'_>,
    ) -> Result<Option<TeamsSelection>, Error> {
        if self.bearer.is_some() {
            return Err(Error::Authentication);
        }
        self.match_control(&self.parse(body)?, pending, policy)
    }

    fn match_control(
        &self,
        event: &Value,
        pending: &TeamsPendingControl,
        policy: &AccessPolicy<'_>,
    ) -> Result<Option<TeamsSelection>, Error> {
        let legacy = self.route(&pending.origin)?;
        if event["recipient"]["isTargeted"] == true {
            return Ok(None);
        }
        // A confirmed native prompt ID anchors the selection. For modern
        // Teams, reject a callback claiming a different reply chain rather
        // than trusting it as a correction to the stored route.
        if !legacy
            && let ChatContext::Thread(original) = pending.origin.context()
            && event["channelData"]["replyChain"]["id"].as_str() != Some(original)
        {
            return Ok(None);
        }
        let list: Option<Vec<_>> = pending.choices.as_ref().map(|c| {
            c.iter()
                .map(|(id, label)| controls::TeamsCardChoice { id, label })
                .collect()
        });
        let menu = list.as_deref().map_or(
            controls::TeamsCardMenu::Approval,
            controls::TeamsCardMenu::StaticChoices,
        );
        let data = controls::TeamsPendingControl {
            bot: &self.bot,
            tenant: &self.tenant,
            conversation: pending.origin.conversation_id(),
            thread: pending.origin.thread_id(),
            actor: pending.origin.sender_id(),
            provider_prompt: &pending.post,
            correlation: &pending.correlation,
            menu,
        };
        let allow = |mode, _: &controls::TeamsPendingControl<'_>| {
            policy.allows(
                &pending.origin,
                match mode {
                    controls::TeamsControlInteraction::Command => Interaction::Command,
                    controls::TeamsControlInteraction::Approval => Interaction::Approval,
                },
            )
        };
        let decision = |d| match d {
            controls::TeamsControlDecision::Approve => TeamsSelection::Approve,
            controls::TeamsControlDecision::Deny => TeamsSelection::Deny,
        };
        if event["type"] == "messageReaction" {
            return Ok(controls::admit_teams_approval_reaction(event, &data, &allow).map(decision));
        }
        Ok(
            controls::admit_teams_card(event, &data, &allow).map(|s| match s {
                controls::TeamsControlSelection::Choice(id) => TeamsSelection::Choice(id.into()),
                controls::TeamsControlSelection::Approval(d) => decision(d),
            }),
        )
    }
}
