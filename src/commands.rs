//! Provider-independent registration metadata and slash-command classification.
//! The catalog does not install or execute commands. Hosts can apply an
//! installation-specific access policy to opt into text commands.

use crate::{
    Message,
    access::{AccessPolicy, Interaction},
};

const MAX_COMMANDS: usize = 100;
const MAX_NAME_BYTES: usize = 32;
const MAX_DESCRIPTION_UNITS: usize = 100;
const MAX_INPUT_BYTES: usize = 16 * 1024;

/// Host-owned metadata for a command, without the leading slash.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandSpec<'a> {
    pub name: &'a str,
    pub description: &'a str,
}

/// Failure validating a catalog. Indices refer to the input slice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CommandCatalogError {
    TooManyCommands,
    InvalidName { index: usize },
    InvalidDescription { index: usize },
    DuplicateName { index: usize },
}

impl std::fmt::Display for CommandCatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::TooManyCommands => write!(f, "catalog exceeds {MAX_COMMANDS} commands"),
            Self::InvalidName { index } => write!(f, "invalid command name at index {index}"),
            Self::InvalidDescription { index } => {
                write!(f, "invalid command description at index {index}")
            }
            Self::DuplicateName { index } => write!(f, "duplicate command at index {index}"),
        }
    }
}

impl std::error::Error for CommandCatalogError {}

/// A catalog used by the host to publish suggestions and resolve names.
#[derive(Clone, Copy, Debug)]
pub struct CommandCatalog<'a> {
    entries: &'a [CommandSpec<'a>],
}

/// A parsed, registered text command. Arguments are untrusted plain text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandInvocation<'catalog, 'input> {
    pub command: CommandSpec<'catalog>,
    pub arguments: &'input str,
}

/// Classification only, not entitlement to execute the command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ParsedCommand<'catalog, 'input> {
    NotCommand,
    /// An apparent slash command with an invalid token or multiline input.
    Malformed,
    /// Well-formed, but not registered here.
    Unknown,
    /// Addressed to another bot, or no trusted local bot username was supplied.
    OtherTarget,
    Matched(CommandInvocation<'catalog, 'input>),
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn valid_target(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl<'a> CommandCatalog<'a> {
    pub fn new(entries: &'a [CommandSpec<'a>]) -> Result<Self, CommandCatalogError> {
        if entries.len() > MAX_COMMANDS {
            return Err(CommandCatalogError::TooManyCommands);
        }
        for (index, item) in entries.iter().enumerate() {
            if !valid_name(item.name) {
                return Err(CommandCatalogError::InvalidName { index });
            }
            if item.description.trim().is_empty()
                || item
                    .description
                    .encode_utf16()
                    .take(MAX_DESCRIPTION_UNITS + 1)
                    .count()
                    > MAX_DESCRIPTION_UNITS
                || item.description.chars().any(char::is_control)
            {
                return Err(CommandCatalogError::InvalidDescription { index });
            }
            if entries[..index].iter().any(|prior| prior.name == item.name) {
                return Err(CommandCatalogError::DuplicateName { index });
            }
        }
        Ok(Self { entries })
    }

    /// Definitions in the caller's order, suitable for a host-owned picker.
    pub fn entries(&self) -> &'a [CommandSpec<'a>] {
        self.entries
    }

    /// Resolve a command name already extracted from a verified native event.
    pub fn get(&self, name: &str) -> Option<CommandSpec<'a>> {
        self.entries.iter().find(|item| item.name == name).copied()
    }

    /// Opt into treating an already authenticated, ordinary chat message as a command.
    ///
    /// Only a registered slash command with a current, explicit command grant
    /// for its exact sender, provider and chat context is admitted. Pass the
    /// policy for the installation that delivered the message. Supply the
    /// configured bot username only for installations that support addressed
    /// text commands. Attachments do not become commands through this path.
    /// This method does not authenticate events, deduplicate, or execute work.
    pub fn admit_text<'input>(
        &self,
        message: &'input Message,
        policy: &AccessPolicy<'_>,
        installed_bot_username: Option<&str>,
    ) -> Option<CommandInvocation<'a, 'input>> {
        if message.attachment().is_some() || !policy.allows(message, Interaction::Command) {
            return None;
        }
        match self.parse(message.text(), installed_bot_username) {
            ParsedCommand::Matched(command) => Some(command),
            _ => None,
        }
    }

    /// Classify exact, single-line text starting with a slash. The optional
    /// installed bot username (without '@') is trusted host configuration,
    /// not data read from the incoming message. Plain-text intent is not
    /// proof that a provider sent a native command.
    pub fn parse<'input>(
        &self,
        text: &'input str,
        installed_bot_username: Option<&str>,
    ) -> ParsedCommand<'a, 'input> {
        let Some(rest) = text.strip_prefix('/') else {
            return ParsedCommand::NotCommand;
        };
        if !rest
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            return ParsedCommand::NotCommand;
        }
        if rest.len() > MAX_INPUT_BYTES || rest.chars().any(|c| c.is_control() && c != '\t') {
            return ParsedCommand::Malformed;
        }
        let end = rest.find([' ', '\t']).unwrap_or(rest.len());
        let token = &rest[..end];
        let (name, target) = match token.split_once('@') {
            Some((name, target)) if valid_target(target) => (name, Some(target)),
            Some(_) => return ParsedCommand::Malformed,
            None => (token, None),
        };
        if !valid_name(name) {
            return ParsedCommand::Malformed;
        }
        if let Some(target) = target
            && !installed_bot_username.is_some_and(|bot| bot.eq_ignore_ascii_case(target))
        {
            return ParsedCommand::OtherTarget;
        }
        match self.get(name) {
            Some(command) => ParsedCommand::Matched(CommandInvocation {
                command,
                arguments: rest[end..].trim_matches([' ', '\t']),
            }),
            None => ParsedCommand::Unknown,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/commands.rs"]
mod tests;

#[cfg(all(
    test,
    any(
        feature = "discord",
        feature = "matrix",
        feature = "mattermost",
        feature = "slack",
        feature = "telegram",
        feature = "whatsapp"
    )
))]
#[path = "../tests/unit/command_fallback.rs"]
pub(crate) mod connector_fixture;
