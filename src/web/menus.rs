//! Host-rendered ordinary choice menus for the web provider.
use super::{Role, WebChat};
use crate::{
    ChatContext, Error, Message, Provider,
    access::{AccessPolicy, Interaction},
};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    sync::Arc,
    time::{Duration, Instant},
};

/// Display guidance, not an authorization rule. Both styles select one item.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WebMenuStyle {
    Buttons,
    Dropdown,
}

/// One host-defined choice. IDs are opaque; labels must be rendered as plain
/// text, never inserted as HTML. This projection is safe to serialize.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct WebMenuChoice<'a> {
    pub id: &'a str,
    pub label: &'a str,
}

/// A live, one-shot menu bound to an exact WebChat instance, actor and row.
/// Keep this opaque handle on the server. Expired, evicted and consumed
/// menus cannot select anything; restart invalidates pending handles.
pub struct WebPendingMenu {
    binding: Arc<()>,
    actor: String,
    source_id: String,
    prompt_id: u64,
    style: WebMenuStyle,
    choices: Vec<(String, String)>,
    expires_at: Instant,
    consumed: bool,
}

impl WebPendingMenu {
    /// Render the controls only on this provider-issued transcript row.
    pub fn prompt_id(&self) -> u64 {
        self.prompt_id
    }

    pub fn style(&self) -> WebMenuStyle {
        self.style
    }

    /// Expose offered IDs and labels, not server-side authorization state.
    pub fn choices(&self) -> impl ExactSizeIterator<Item = WebMenuChoice<'_>> {
        self.choices
            .iter()
            .map(|(id, label)| WebMenuChoice { id, label })
    }
}

impl WebChat {
    /// Post an ordinary command menu in the original conversation/thread.
    /// The source actor needs a current Command grant, not Text or Approval.
    /// The host renders the menu beside the returned prompt row.
    pub fn post_choice_menu(
        &self,
        to: &Message,
        text: &str,
        style: WebMenuStyle,
        choices: &[WebMenuChoice<'_>],
        ttl: Duration,
        policy: &AccessPolicy<'_>,
    ) -> Result<WebPendingMenu, Error> {
        self.require_origin(to)?;
        if !policy.allows(to, Interaction::Command) {
            return Err(Error::Authentication);
        }
        let cap = match style {
            WebMenuStyle::Buttons => 5,
            WebMenuStyle::Dropdown => 25,
        };
        let mut ids = BTreeSet::new();
        if ttl.is_zero()
            || ttl > Duration::from_secs(15 * 60)
            || choices.is_empty()
            || choices.len() > cap
            || choices.iter().any(|choice| {
                !valid_id(choice.id)
                    || !ids.insert(choice.id)
                    || choice.label.trim().is_empty()
                    || choice.label.chars().any(char::is_control)
                    || choice.label.encode_utf16().take(81).count() > 80
            })
        {
            return Err(Error::Configuration);
        }
        let expires_at = Instant::now() + ttl;
        let receipt = self.deliver(to, text, None, false, None)?;
        Ok(WebPendingMenu {
            binding: self.inner.binding.clone(),
            actor: to.sender_id().to_owned(),
            source_id: to.event_id().to_owned(),
            prompt_id: receipt.message_id.parse().map_err(|_| Error::Payload)?,
            style,
            choices: choices
                .iter()
                .map(|c| (c.id.into(), c.label.into()))
                .collect(),
            expires_at,
            consumed: false,
        })
    }

    /// Verify and consume an offered ID once. Derive `authenticated_actor`
    /// from the verified session, never the request body. The host owns
    /// durable action state and execution; this method neither queues nor
    /// executes an agent turn. Serialize mutable access to one server handle.
    pub fn admit_choice_click(
        &self,
        pending: &mut WebPendingMenu,
        authenticated_actor: &str,
        prompt_id: u64,
        choice_id: &str,
        policy: &AccessPolicy<'_>,
    ) -> Result<String, Error> {
        if !Arc::ptr_eq(&pending.binding, &self.inner.binding) {
            return Err(Error::WrongDestination);
        }
        let context = self
            .inner
            .thread_id
            .as_deref()
            .map_or(ChatContext::Main, ChatContext::Thread);
        if authenticated_actor != pending.actor
            || prompt_id != pending.prompt_id
            || !policy.matches(
                Provider::Web,
                &self.inner.conversation_id,
                context,
                authenticated_actor,
                Interaction::Command,
            )
        {
            return Err(Error::Authentication);
        }
        if pending.consumed || Instant::now() >= pending.expires_at {
            return Err(Error::TurnClosed);
        }
        let Some((selected, _)) = pending.choices.iter().find(|(id, _)| id == choice_id) else {
            return Err(Error::Payload);
        };
        let state = self.state()?;
        if !state.transcript.iter().any(|row| {
            row.value.id == prompt_id
                && row.value.role == Role::Assistant
                && row.value.in_reply_to.as_deref() == Some(pending.source_id.as_str())
        }) {
            return Err(Error::WrongDestination);
        }
        pending.consumed = true;
        Ok(selected.clone())
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[cfg(test)]
#[path = "../../tests/unit/web/menus.rs"]
mod tests;
