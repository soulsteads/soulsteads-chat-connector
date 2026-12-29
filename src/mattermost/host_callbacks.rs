//! Provider wire helpers for a host-owned Mattermost slash/action listener.
//! The host authenticates its proxy, chooses the command verifier, and owns
//! team/actor/channel admission, replay claims and any command effects.
use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::BTreeMap};

pub const HOST_CALLBACK_MAX_BYTES: usize = 16 * 1024;

/// Decoded provider IDs for a custom command or ephemeral menu action.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostConversation<'a> {
    pub user: &'a str,
    pub channel: &'a str,
    pub root: &'a str,
}

impl<'a> HostConversation<'a> {
    pub fn from_wire(user: &'a str, channel: &'a str, root: &'a str) -> Option<Self> {
        (super::valid_id(user)
            && super::valid_id(channel)
            && (root.is_empty() || super::valid_id(root)))
        .then_some(Self {
            user,
            channel,
            root,
        })
    }
}

pub struct HostSlashForm<'a>(BTreeMap<Cow<'a, str>, Cow<'a, str>>);

impl<'a> HostSlashForm<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.is_empty() || bytes.len() > HOST_CALLBACK_MAX_BYTES {
            return Err(Error::Payload);
        }
        let mut fields = BTreeMap::new();
        for (key, value) in url::form_urlencoded::parse(bytes) {
            if matches!(
                key.as_ref(),
                "team_id"
                    | "channel_id"
                    | "user_id"
                    | "root_id"
                    | "token"
                    | "command"
                    | "trigger_id"
                    | "text"
            ) && fields.insert(key, value).is_some()
            {
                return Err(Error::Payload);
            }
        }
        Ok(Self(fields))
    }

    pub fn field(&self, name: &str) -> Result<&str, Error> {
        self.0.get(name).map(Cow::as_ref).ok_or(Error::Payload)
    }

    /// Missing fields are reported only when read, so the host controls
    /// precedence between wire failures, credential checks and scope policy.
    pub fn command(&self) -> Result<&str, Error> {
        self.field("command")
    }

    pub fn user_id(&self) -> Result<&str, Error> {
        self.field("user_id")
    }

    pub fn channel_id(&self) -> Result<&str, Error> {
        self.field("channel_id")
    }

    /// An empty root is a channel-composer invocation; absence is malformed.
    pub fn root_id(&self) -> Result<&str, Error> {
        self.field("root_id")
    }

    pub fn conversation(&self) -> Result<HostConversation<'_>, Error> {
        HostConversation::from_wire(self.user_id()?, self.channel_id()?, self.root_id()?)
            .ok_or(Error::Payload)
    }

    /// Decode the provider's user and channel when the host will independently
    /// verify an explicit post permalink. An absent root supplies no hint. An
    /// invalid supplied root is still a wire error.
    pub fn conversation_with_optional_root(&self) -> Result<HostConversation<'_>, Error> {
        HostConversation::from_wire(
            self.user_id()?,
            self.channel_id()?,
            self.root_id().unwrap_or_default(),
        )
        .ok_or(Error::Payload)
    }

    pub fn team_id(&self) -> Result<&str, Error> {
        self.field("team_id")
    }

    pub fn text(&self) -> Result<&str, Error> {
        self.field("text")
    }

    /// The same command token is required in both provider locations. The
    /// host supplies its existing credential verifier; no token is logged.
    pub fn authenticate(
        &self,
        authorization: Option<&str>,
        verify: impl Fn(&str) -> bool,
    ) -> Result<(), Error> {
        if !verify(self.field("token")?)
            || !authorization
                .and_then(|header| header.split_once(' '))
                .is_some_and(|(scheme, value)| {
                    scheme.eq_ignore_ascii_case("token") && verify(value)
                })
        {
            return Err(Error::Authentication);
        }
        Ok(())
    }

    pub fn trigger(&self) -> Result<&str, Error> {
        let id = self.field("trigger_id")?;
        if id.is_empty() || id.len() > 1024 || !id.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Payload);
        }
        Ok(id)
    }
}

#[derive(Deserialize)]
pub struct HostPick {
    pub user_id: String,
    pub channel_id: String,
    pub team_id: String,
    post_id: String,
    #[serde(rename = "type")]
    kind: String,
    pub context: HostPickContext,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostPickContext {
    pub menu: String,
    pub root: String,
    pub selected_option: String,
}

impl HostPick {
    pub fn conversation(&self) -> Option<HostConversation<'_>> {
        HostConversation::from_wire(&self.user_id, &self.channel_id, &self.context.root)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > HOST_CALLBACK_MAX_BYTES {
            return Err(Error::Payload);
        }
        let call: Self = serde_json::from_slice(bytes).map_err(|_| Error::Payload)?;
        if !super::valid_id(&call.post_id)
            || call.kind != "select"
            || call.context.menu.len() != 64
            || !call.context.menu.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::Payload);
        }
        Ok(call)
    }
}

pub fn host_slash_text(text: &str) -> Value {
    json!({"response_type":"ephemeral","skip_slack_parsing":true,"text":text})
}

pub fn host_action_text(text: &str) -> Value {
    json!({"ephemeral_text":text,"skip_slack_parsing":true})
}

pub struct HostPicker<'a, OptionWire = Value> {
    pub text: &'a str,
    pub fallback: &'a str,
    pub id: &'a str,
    pub label: &'a str,
    pub options: &'a [OptionWire],
    pub callback: &'a str,
    pub menu: &'a str,
    pub root: &'a str,
}

/// An option's value is a host-selected opaque key, not a backend model ID.
#[derive(Serialize)]
pub struct HostPickerOption<'a> {
    text: Cow<'a, str>,
    value: &'a str,
}

impl HostPicker<'_> {
    /// Build an option for the typed picker while retaining the legacy
    /// `HostPicker<'_>` API for callers with pre-serialized options.
    pub fn option<'a>(text: impl Into<Cow<'a, str>>, value: &'a str) -> HostPickerOption<'a> {
        HostPickerOption {
            text: text.into(),
            value,
        }
    }
}

impl<OptionWire: Serialize> HostPicker<'_, OptionWire> {
    pub fn render(self) -> Value {
        let mut body = host_slash_text(self.text);
        body["attachments"] = json!([{"fallback":self.fallback,"actions":[{
            "id":self.id,"type":"select","name":self.label,"options":self.options,
            "integration":{"url":self.callback,"context":{"menu":self.menu,"root":self.root}},
        }]}]);
        body
    }
}
