//! Telegram mention evidence, not a command grant or authorization decision.
use super::Telegram;
use crate::{Destination, Error, Message};
use serde_json::Value;

const MAX_TEXT_BYTES: usize = 16 * 1024;
const MAX_ENTITIES: usize = 128;

/// How the original Telegram text refers to a host-configured bot username.
/// This is only addressing evidence; the host must independently authenticate
/// and admit the sender and decide whether to handle the message or a command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TelegramAddress<'a> {
    /// No supported mention of the configured bot was found.
    Unaddressed,
    /// An exact leading mention; `text` is the trimmed remainder. The
    /// original `Message::text` and private reply destination are unchanged.
    Leading { text: &'a str },
    /// A provider mention entity occurs within the ordinary text. It is
    /// not removed; inline mentions in slash command arguments are excluded.
    Inline,
}

/// Address evidence for a leading `/command@bot` token. This does not admit a sender.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TelegramCommandAddress<'a> {
    /// The first token is not a syntactically supported addressed command.
    Unaddressed,
    /// The command names a different or unavailable bot.
    OtherBot,
    /// Command and trailing text retain their original spelling and whitespace.
    Addressed { command: &'a str, suffix: &'a str },
}

/// Parse the host's legacy addressed-command syntax after trimming surrounding whitespace.
pub fn parse_command_address<'a>(text: &'a str, username: &str) -> TelegramCommandAddress<'a> {
    let text = text.trim();
    let Some(word) = text.split_whitespace().next() else {
        return TelegramCommandAddress::Unaddressed;
    };
    if !word.starts_with('/') {
        return TelegramCommandAddress::Unaddressed;
    }
    let Some((command, target)) = word.split_once('@') else {
        return TelegramCommandAddress::Unaddressed;
    };
    if !(2..=33).contains(&command.len())
        || !command[1..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return TelegramCommandAddress::Unaddressed;
    }
    if username.is_empty() || !target.eq_ignore_ascii_case(username) {
        return TelegramCommandAddress::OtherBot;
    }
    TelegramCommandAddress::Addressed {
        command,
        suffix: &text[word.len()..],
    }
}

#[derive(Clone, Debug)]
pub(crate) enum MentionMetadata {
    Missing,
    Unavailable,
    Spans(Vec<(usize, usize)>),
}

fn utf16_boundary(text: &str, offset: u64) -> Option<usize> {
    let mut position = 0;
    for (index, character) in text.char_indices() {
        if position == offset {
            return Some(index);
        }
        position += character.len_utf16() as u64;
        if position > offset {
            return None;
        }
    }
    (position == offset).then_some(text.len())
}

impl MentionMetadata {
    pub(super) fn from_entities(text: &str, entities: &Value) -> Self {
        if text.len() > MAX_TEXT_BYTES {
            return Self::Unavailable;
        }
        Self::decode(text, entities, MAX_ENTITIES)
    }

    pub(super) fn decode(text: &str, entities: &Value, max_entities: usize) -> Self {
        if entities.is_null() {
            return Self::Missing;
        }
        let Some(entities) = entities
            .as_array()
            .filter(|items| items.len() <= max_entities)
        else {
            return Self::Unavailable;
        };
        let spans = entities
            .iter()
            .filter(|entity| entity["type"] == "mention")
            .filter_map(|entity| {
                let offset = entity["offset"].as_u64()?;
                let length = entity["length"].as_u64()?.checked_add(offset)?;
                let start = utf16_boundary(text, offset)?;
                let end = utf16_boundary(text, length)?;
                (start < end).then_some((start, end))
            })
            .collect();
        Self::Spans(spans)
    }

    fn classify<'a>(&self, text: &'a str, username: &str) -> TelegramAddress<'a> {
        if username.is_empty()
            || username.len() > 32
            || !username
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return TelegramAddress::Unaddressed;
        }
        match self.mentions(text, username) {
            (_, Some(end)) => TelegramAddress::Leading {
                text: text[end..].trim(),
            },
            (true, None) if !text.trim_start().starts_with('/') => TelegramAddress::Inline,
            _ => TelegramAddress::Unaddressed,
        }
    }

    pub(super) fn mentions(&self, text: &str, username: &str) -> (bool, Option<usize>) {
        if username.is_empty() {
            return (false, None);
        }
        let matches = |start: usize, end: usize| {
            text.get(start..end)
                .and_then(|token| token.strip_prefix('@'))
                .is_some_and(|name| name.eq_ignore_ascii_case(username))
                && !text
                    .as_bytes()
                    .get(end)
                    .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        };
        match self {
            Self::Missing => {
                // Legacy entity-less messages only recognize leading addresses.
                let start = text.len() - text.trim_start().len();
                let end = start + 1 + username.len();
                if matches(start, end) {
                    return (true, Some(end));
                }
            }
            Self::Spans(spans) => {
                let mut inline = false;
                for &(start, end) in spans {
                    if matches(start, end) {
                        if text[..start].trim().is_empty() {
                            return (true, Some(end));
                        }
                        inline = true;
                    }
                }
                return (inline, None);
            }
            Self::Unavailable => {}
        }
        (false, None)
    }
}

impl Telegram {
    /// Classify mentions using the original text/caption's Telegram UTF-16
    /// entities and a trusted host-configured bot username (without `@`).
    /// No I/O, authorization, normalization of `Message::text`, or routing
    /// change occurs. Commands addressed as `/command@bot` remain the separate
    /// responsibility of `crate::commands::CommandCatalog::parse` and host
    /// policy. Oversized entity sets (>128) or text (>16 KiB) do not yield
    /// mention evidence; ordinary polling and reply behavior are unchanged.
    pub fn message_address<'a>(
        &self,
        message: &'a Message,
        installed_bot_username: &str,
    ) -> Result<TelegramAddress<'a>, Error> {
        match message.destination.as_ref() {
            Destination::Telegram { bot, mentions, .. } if bot == &self.bot_id => {
                Ok(mentions.classify(message.text(), installed_bot_username))
            }
            _ => Err(Error::WrongDestination),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/telegram/address.rs"]
mod tests;
