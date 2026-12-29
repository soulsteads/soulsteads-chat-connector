use super::{ChatKind, ChatPage, DiscoveryError, PAGE_SIZE, Position, Reader, read, row};
use crate::chat_selection::slack_channel_id;

const TYPES: [(&str, ChatKind); 4] = [
    ("public_channel", ChatKind::Channel),
    ("private_channel", ChatKind::Channel),
    ("mpim", ChatKind::GroupDirect),
    ("im", ChatKind::Direct),
];

pub(super) async fn page(
    reader: &Reader<'_>,
    position: Option<&Position>,
) -> Result<ChatPage, DiscoveryError> {
    let (start, starting_token) = match position {
        None => (0, None),
        Some(Position::Slack { category, token }) => (*category, token.as_deref()),
        _ => return Err(DiscoveryError::InvalidCursor),
    };
    let mut partial = false;
    for (category, (kind, chat_kind)) in TYPES.iter().enumerate().skip(start) {
        let token = if category == start {
            starting_token
        } else {
            None
        };
        let mut request = reader
            .request(&["api", "users.conversations"], false)?
            .query(&[("types", *kind), ("exclude_archived", "true")])
            .query(&[("limit", PAGE_SIZE)]);
        if let Some(token) = token {
            request = request.query(&[("cursor", token)]);
        }
        let response = read(request).await?;
        if response["ok"] != true {
            if response["error"] == "missing_scope" {
                partial = true;
                continue;
            }
            return Err(DiscoveryError::LookupFailed);
        }
        let items = response["channels"]
            .as_array()
            .ok_or(DiscoveryError::LookupFailed)?;
        if items.len() > PAGE_SIZE {
            return Err(DiscoveryError::LookupFailed);
        }
        let mut rooms = Vec::new();
        for channel in items {
            let Some(id) = channel["id"].as_str().filter(|id| slack_channel_id(id)) else {
                partial = true;
                continue;
            };
            if channel["is_archived"] == true || channel["is_member"] == false {
                continue;
            }
            let expected = match chat_kind {
                ChatKind::Direct => id.starts_with('D') && channel["is_im"] == true,
                ChatKind::GroupDirect => id.starts_with('G') && channel["is_mpim"] == true,
                ChatKind::Channel => !id.starts_with('D') && channel["is_mpim"] != true,
                _ => false,
            };
            if !expected {
                partial = true;
                continue;
            }
            // Slack DMs can have only user IDs. Keep the room ID rather than
            // returning someone else's identity or requesting their profile.
            if !rooms
                .iter()
                .any(|room: &super::DiscoveredChat| room.id == id)
            {
                rooms.push(row(id, channel["name"].as_str(), *chat_kind));
            }
        }
        let next = response["response_metadata"]["next_cursor"]
            .as_str()
            .unwrap_or("");
        let next_cursor = if !next.is_empty() {
            if next.len() > 512
                || !next
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"+/=._-".contains(&c))
                || Some(next) == token
            {
                return Err(DiscoveryError::LookupFailed);
            }
            Some(reader.cursor(Position::Slack {
                category,
                token: Some(next.to_owned()),
            }))
        } else if category + 1 < TYPES.len() {
            Some(reader.cursor(Position::Slack {
                category: category + 1,
                token: None,
            }))
        } else {
            None
        };
        if !rooms.is_empty() || !next.is_empty() {
            return Ok(ChatPage {
                rooms,
                next_cursor,
                partial,
            });
        }
    }
    Ok(ChatPage {
        partial,
        ..ChatPage::default()
    })
}
