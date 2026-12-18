//! Signed, workspace-scoped classic Slack slash commands.
use super::{Slack, id};
use crate::{
    ChatContext, Error, Provider,
    access::{AccessPolicy, Interaction},
    commands::{CommandCatalog, CommandSpec},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_FORM: usize = 32 * 1024;
const MAX_FIELDS: usize = 32;
const MAX_ARGUMENTS: usize = 4096;

fn valid_name(name: &str) -> bool {
    name.len() <= 31
}

/// A verified, main-chat invocation. The raw trigger ID, deprecated token
/// and response URL are deliberately unavailable. The host must claim
/// `replay_key` atomically before acting and apply action-specific policy.
#[derive(PartialEq, Eq)]
pub struct SlackSlashCommand<'a> {
    pub command: CommandSpec<'a>,
    pub channel_id: String,
    pub sender_id: String,
    pub arguments: String,
    pub replay_key: String,
}

impl std::fmt::Debug for SlackSlashCommand<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlackSlashCommand")
            .field("command", &self.command.name)
            .finish_non_exhaustive()
    }
}

impl Slack {
    /// Verify the original signed form body from Slack, exact workspace and
    /// app, a registered command, and current main-chat command policy.
    /// The host owns acknowledgment (within 3 seconds), replay protection,
    /// and execution. Never use this for slash-like text arriving in a thread.
    pub fn slash_command<'a>(
        &self,
        catalog: &CommandCatalog<'a>,
        timestamp: &str,
        signature: &str,
        content_type: &str,
        body: &[u8],
        policy: &AccessPolicy<'_>,
    ) -> Result<SlackSlashCommand<'a>, Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Authentication)?
            .as_secs();
        self.slash_command_at(
            catalog,
            timestamp,
            signature,
            content_type,
            body,
            now,
            policy,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn slash_command_at<'a>(
        &self,
        catalog: &CommandCatalog<'a>,
        timestamp: &str,
        signature: &str,
        content_type: &str,
        body: &[u8],
        now: u64,
        policy: &AccessPolicy<'_>,
    ) -> Result<SlackSlashCommand<'a>, Error> {
        let mime = content_type.split(';').next().unwrap_or_default().trim();
        if body.is_empty()
            || body.len() > MAX_FORM
            || !mime.eq_ignore_ascii_case("application/x-www-form-urlencoded")
        {
            return Err(Error::Payload);
        }
        self.verify_signature(timestamp, signature, body, now)?;
        self.admit_slash(catalog, policy, parse_form(body)?)
    }

    pub(super) fn admit_slash<'a>(
        &self,
        catalog: &CommandCatalog<'a>,
        policy: &AccessPolicy<'_>,
        mut data: BTreeMap<String, String>,
    ) -> Result<SlackSlashCommand<'a>, Error> {
        if data.get("team_id").map(String::as_str) != Some(&self.workspace)
            || data.get("api_app_id").map(String::as_str) != Some(&self.app)
            || data.contains_key("thread_ts")
            || data.contains_key("thread_id")
            || data
                .get("is_enterprise_install")
                .is_some_and(|v| v != "false")
        {
            return Err(Error::WrongDestination);
        }
        let command = data
            .get("command")
            .and_then(|s| s.strip_prefix('/'))
            .filter(|s| valid_name(s))
            .and_then(|s| catalog.get(s))
            .ok_or(Error::WrongDestination)?;
        let channel = take_id(&mut data, "channel_id")?;
        let sender = take_id(&mut data, "user_id")?;
        if !channel.starts_with(['C', 'G', 'D'])
            || !sender.starts_with(['U', 'W'])
            || !policy.matches(
                Provider::Slack,
                &channel,
                ChatContext::Main,
                &sender,
                Interaction::Command,
            )
        {
            return Err(Error::WrongDestination);
        }
        let arguments = data.remove("text").ok_or(Error::Payload)?;
        if arguments.len() > MAX_ARGUMENTS || arguments.chars().any(|c| c.is_control() && c != '\t')
        {
            return Err(Error::Payload);
        }
        let trigger = data
            .remove("trigger_id")
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 256
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            })
            .ok_or(Error::Payload)?;
        // Do not retain the raw short-lived modal trigger credential.
        let mut hash = Sha256::new();
        hash.update(b"soulsteads.slack.slash.v1\0");
        hash.update(self.workspace.as_bytes());
        hash.update([0]);
        hash.update(self.app.as_bytes());
        hash.update([0]);
        hash.update(trigger.as_bytes());
        Ok(SlackSlashCommand {
            command,
            channel_id: channel,
            sender_id: sender,
            arguments,
            replay_key: format!("{:x}", hash.finalize()),
        })
    }
}

fn take_id(data: &mut BTreeMap<String, String>, name: &str) -> Result<String, Error> {
    data.remove(name).filter(|v| id(v)).ok_or(Error::Payload)
}
fn parse_form(body: &[u8]) -> Result<BTreeMap<String, String>, Error> {
    let mut result = BTreeMap::new();
    for (count, pair) in body.split(|&b| b == b'&').enumerate() {
        if count == MAX_FIELDS {
            return Err(Error::Payload);
        }
        let pos = pair.iter().position(|&b| b == b'=').ok_or(Error::Payload)?;
        let name = decode(&pair[..pos])?;
        let value = decode(&pair[pos + 1..])?;
        if name.is_empty()
            || name.len() > 64
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || result.insert(name, value).is_some()
        {
            return Err(Error::Payload);
        }
    }
    Ok(result)
}
fn decode(value: &[u8]) -> Result<String, Error> {
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let mut value = value.iter().copied();
    let mut bytes = vec![];
    while let Some(b) = value.next() {
        bytes.push(match b {
            b'+' => b' ',
            b'%' => value
                .next()
                .and_then(hex)
                .zip(value.next().and_then(hex))
                .map(|(h, l)| h * 16 + l)
                .ok_or(Error::Payload)?,
            b => b,
        });
    }
    String::from_utf8(bytes).map_err(|_| Error::Payload)
}

/// Build a fragment of an existing Slack app manifest without contacting
/// Slack. Merge the commands and `commands` scope into the existing manifest
/// rather than replacing its features. URL must come from host configuration.
pub fn slack_slash_manifest_fragment(
    catalog: &CommandCatalog<'_>,
    request_url: &str,
) -> Result<Value, Error> {
    let url = reqwest::Url::parse(request_url).map_err(|_| Error::Configuration)?;
    if request_url.len() > 3000
        || url.scheme() != "https"
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(1..=50).contains(&catalog.entries().len())
        || catalog.entries().iter().any(|c| !valid_name(c.name))
    {
        return Err(Error::Configuration);
    }
    let definitions = catalog
        .entries()
        .iter()
        .map(|spec| {
            json!({
                "command":format!("/{}",spec.name),"description":spec.description,
                "url":url.as_str(),"should_escape":false
            })
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"features":{"slash_commands":definitions},"oauth_config":{"scopes":{"bot":["commands"]}}}),
    )
}

#[cfg(test)]
#[path = "../../tests/unit/slack/slash.rs"]
mod tests;
