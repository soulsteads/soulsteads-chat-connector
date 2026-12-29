//! Read a bounded inventory for the connector's existing identity.
//!
//! Calls never join a room, poll messages, or enumerate participants. Hosts
//! should only offer discovery to the operator who approved this connection.

mod discord;
mod self_hosted;
mod slack;
#[cfg(test)]
mod tests;

use super::trusted_server;
use crate::Provider;
use crate::bounded_chat_label as label;
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use std::time::Duration;
use url::Url;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_BODY: usize = 512 * 1024;
const PAGE_SIZE: usize = 24;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ChatKind {
    Channel,
    Direct,
    GroupDirect,
    Thread,
    Group,
}

#[derive(Debug, Eq, PartialEq, serde::Serialize)]
pub struct DiscoveredChat {
    pub id: String,
    pub label: Option<String>,
    pub kind: ChatKind,
}

#[derive(Default)]
pub struct ChatPage {
    pub rooms: Vec<DiscoveredChat>,
    pub next_cursor: Option<ChatCursor>,
    /// The provider did not expose some room types, scopes or entries. The
    /// presence of a continuation alone does not make this page partial.
    pub partial: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum DiscoveryError {
    #[error(
        "This provider cannot list chats safely for this connection. Enter a chat link or room ID."
    )]
    ManualSelectionRequired,
    #[error("Start the linked WhatsApp device to list its groups, or enter a chat link or ID.")]
    LinkedDeviceRequired,
    #[error("Save the required connector credential and server before listing chats.")]
    MissingConnection,
    #[error("The chat list continuation does not match this connection. Start the list again.")]
    InvalidCursor,
    #[error(
        "The provider could not list accessible chats. Check the connector's read permissions or enter a chat link or ID."
    )]
    LookupFailed,
}

/// Private, typed continuation. A host should retain it alongside the reviewed
/// connection and authenticated operator. It cannot be serialized or formatted.
#[derive(Clone)]
pub struct ChatCursor {
    server: Option<Url>,
    position: Position,
}

#[derive(Clone)]
enum Position {
    Slack {
        category: usize,
        tokens: Vec<String>,
        incomplete: bool,
    },
    Discord {
        after_guild: Option<String>,
        guild: Option<String>,
        after_room: Option<String>,
    },
    Matrix {
        after: String,
    },
    Mattermost {
        after: String,
    },
    #[cfg(all(feature = "whatsapp-linked-device", unix))]
    WhatsApp {
        after: String,
        device: std::sync::Weak<whatsapp_rust::Client>,
    },
}

pub struct DiscoveryConnection<'a> {
    pub credential: Option<&'a str>,
    /// Only Matrix and Mattermost use a configured provider server.
    pub server: Option<&'a str>,
}

/// Fetch one page from a provider API without starting its consumer. Telegram
/// returns `ManualSelectionRequired` because the Bot API has no room inventory.
/// A linked WhatsApp device lists groups through its separate active capability.
pub async fn discover_chats(
    provider: Provider,
    connection: DiscoveryConnection<'_>,
    cursor: Option<&ChatCursor>,
) -> Result<ChatPage, DiscoveryError> {
    discover(provider, connection, cursor, None).await
}

async fn discover(
    provider: Provider,
    connection: DiscoveryConnection<'_>,
    cursor: Option<&ChatCursor>,
    fixture_origin: Option<&str>,
) -> Result<ChatPage, DiscoveryError> {
    let base = match provider {
        Provider::Slack => fixed_url("https://slack.com", fixture_origin)?,
        Provider::Discord => fixed_url("https://discord.com", fixture_origin)?,
        Provider::Matrix | Provider::Mattermost => {
            trusted_server(connection.server).map_err(|_| DiscoveryError::MissingConnection)?
        }
        Provider::Telegram | Provider::Web => return Err(DiscoveryError::ManualSelectionRequired),
        Provider::WhatsApp => return Err(DiscoveryError::LinkedDeviceRequired),
    };
    let credential = connection
        .credential
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 4_096
                && !value.contains("{env:")
                && value.bytes().all(|byte| byte.is_ascii_graphic())
        })
        .ok_or(DiscoveryError::MissingConnection)?;
    let reader = Reader {
        base,
        credential,
        client: crate::http::request_client(REQUEST_TIMEOUT, false)
            .map_err(|_| DiscoveryError::LookupFailed)?,
    };
    let position = if let Some(cursor) = cursor {
        if cursor.server.as_ref() != Some(&reader.base) {
            return Err(DiscoveryError::InvalidCursor);
        }
        Some(&cursor.position)
    } else {
        None
    };
    tokio::time::timeout(DISCOVERY_TIMEOUT, async {
        match provider {
            Provider::Slack => slack::page(&reader, position).await,
            Provider::Discord => discord::page(&reader, position).await,
            Provider::Matrix => self_hosted::matrix(&reader, position).await,
            Provider::Mattermost => self_hosted::mattermost(&reader, position).await,
            _ => Err(DiscoveryError::ManualSelectionRequired),
        }
    })
    .await
    .map_err(|_| DiscoveryError::LookupFailed)?
}

fn fixed_url(production: &str, fixture: Option<&str>) -> Result<Url, DiscoveryError> {
    Url::parse(fixture.unwrap_or(production)).map_err(|_| DiscoveryError::LookupFailed)
}

#[derive(Clone)]
struct Reader<'a> {
    base: Url,
    credential: &'a str,
    client: Client,
}

impl Reader<'_> {
    fn request(&self, parts: &[&str], discord: bool) -> Result<RequestBuilder, DiscoveryError> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| DiscoveryError::LookupFailed)?
            .pop_if_empty()
            .extend(parts.iter().copied());
        let request = self.client.get(url);
        Ok(if discord {
            request.header(
                reqwest::header::AUTHORIZATION,
                format!("Bot {}", self.credential),
            )
        } else {
            request.bearer_auth(self.credential)
        })
    }

    async fn get(&self, parts: &[&str]) -> Result<Value, DiscoveryError> {
        read(self.request(parts, false)?).await
    }

    fn cursor(&self, position: Position) -> ChatCursor {
        ChatCursor {
            server: Some(self.base.clone()),
            position,
        }
    }
}

async fn read(request: RequestBuilder) -> Result<Value, DiscoveryError> {
    crate::http::body_json_with_limit(request, MAX_BODY)
        .await
        .map_err(|_| DiscoveryError::LookupFailed)
}

fn row(id: &str, name: Option<&str>, kind: ChatKind) -> DiscoveredChat {
    DiscoveredChat {
        id: id.to_owned(),
        label: label(name),
        kind,
    }
}

fn bounded_rooms(
    mut rooms: Vec<DiscoveredChat>,
    after: Option<&str>,
) -> (Vec<DiscoveredChat>, bool) {
    rooms.retain(|room| after.is_none_or(|after| room.id.as_str() > after));
    rooms.sort_unstable_by(|left, right| left.id.cmp(&right.id));
    rooms.dedup_by(|left, right| left.id == right.id);
    let more = rooms.len() > PAGE_SIZE;
    rooms.truncate(PAGE_SIZE);
    (rooms, more)
}

#[cfg(all(feature = "whatsapp-linked-device", unix))]
pub(crate) fn whatsapp_after<'a>(
    cursor: Option<&'a ChatCursor>,
    device: &std::sync::Weak<whatsapp_rust::Client>,
) -> Result<Option<&'a str>, DiscoveryError> {
    match cursor {
        None => Ok(None),
        Some(ChatCursor {
            server: None,
            position:
                Position::WhatsApp {
                    after,
                    device: owner,
                },
        }) if owner.ptr_eq(device) => Ok(Some(after)),
        _ => Err(DiscoveryError::InvalidCursor),
    }
}

#[cfg(all(feature = "whatsapp-linked-device", unix))]
pub(crate) fn whatsapp_page(
    rooms: Vec<DiscoveredChat>,
    after: Option<&str>,
    device: &std::sync::Weak<whatsapp_rust::Client>,
) -> ChatPage {
    let (rooms, more) = bounded_rooms(rooms, after);
    let next_cursor = rooms.last().filter(|_| more).map(|last| ChatCursor {
        server: None,
        position: Position::WhatsApp {
            after: last.id.clone(),
            device: device.clone(),
        },
    });
    // The linked-device view covers groups. It does not enumerate contacts.
    ChatPage {
        rooms,
        next_cursor,
        partial: true,
    }
}
