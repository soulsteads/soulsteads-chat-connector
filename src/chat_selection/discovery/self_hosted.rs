use super::{ChatKind, ChatPage, DiscoveryError, Position, Reader, bounded_rooms, label, row};
use crate::chat_selection::{matrix_id, mattermost_id};
use tokio::task::JoinSet;

pub(super) async fn matrix(
    reader: &Reader<'_>,
    position: Option<&Position>,
) -> Result<ChatPage, DiscoveryError> {
    let after = match position {
        None => None,
        Some(Position::Matrix { after }) => Some(after.as_str()),
        _ => return Err(DiscoveryError::InvalidCursor),
    };
    let response = reader
        .get(&["_matrix", "client", "v3", "joined_rooms"])
        .await?;
    let ids = response["joined_rooms"]
        .as_array()
        .ok_or(DiscoveryError::LookupFailed)?;
    let valid_rooms = ids
        .iter()
        .filter_map(|id| {
            id.as_str()
                .filter(|id| matrix_id(id, '!'))
                .map(|id| row(id, None, ChatKind::Channel))
        })
        .collect::<Vec<_>>();
    let partial = valid_rooms.len() != ids.len();
    let (mut rooms, more) = bounded_rooms(valid_rooms, after);
    let mut names = JoinSet::new();
    for (index, room) in rooms.iter().enumerate() {
        let request = reader.request(
            &[
                "_matrix",
                "client",
                "v3",
                "rooms",
                &room.id,
                "state",
                "m.room.name",
            ],
            false,
        )?;
        names.spawn(async move {
            let name = crate::http::body_json_with_limit(request, 8 * 1024)
                .await
                .ok()
                .and_then(|state| label(state["name"].as_str()));
            (index, name)
        });
    }
    while let Some(result) = names.join_next().await {
        let (index, name) = result.map_err(|_| DiscoveryError::LookupFailed)?;
        rooms[index].label = name;
    }
    let next_cursor = rooms.last().filter(|_| more).map(|room| {
        reader.cursor(Position::Matrix {
            after: room.id.clone(),
        })
    });
    Ok(ChatPage {
        rooms,
        next_cursor,
        partial,
    })
}

pub(super) async fn mattermost(
    reader: &Reader<'_>,
    position: Option<&Position>,
) -> Result<ChatPage, DiscoveryError> {
    let after = match position {
        None => None,
        Some(Position::Mattermost { after }) => Some(after.as_str()),
        _ => return Err(DiscoveryError::InvalidCursor),
    };
    let channels = reader
        .get(&["api", "v4", "users", "me", "channels"])
        .await?;
    let channels = channels.as_array().ok_or(DiscoveryError::LookupFailed)?;
    let mut items = Vec::new();
    let mut partial = false;
    for channel in channels {
        if channel["delete_at"].as_u64().is_some_and(|when| when != 0) {
            continue;
        }
        let Some(id) = channel["id"].as_str().filter(|id| mattermost_id(id)) else {
            partial = true;
            continue;
        };
        let kind = match (channel["type"].as_str(), channel["team_id"].as_str()) {
            (Some("O" | "P"), Some(team)) if mattermost_id(team) => ChatKind::Channel,
            (Some("D"), Some("")) => ChatKind::Direct,
            (Some("G"), Some("")) => ChatKind::GroupDirect,
            _ => {
                partial = true;
                continue;
            }
        };
        // Private conversation display names can contain participant IDs.
        let title = (kind == ChatKind::Channel)
            .then(|| {
                channel["display_name"]
                    .as_str()
                    .or_else(|| channel["name"].as_str())
            })
            .flatten();
        items.push(row(id, title, kind));
    }
    let (rooms, more) = bounded_rooms(items, after);
    let next_cursor = rooms.last().filter(|_| more).map(|room| {
        reader.cursor(Position::Mattermost {
            after: room.id.clone(),
        })
    });
    Ok(ChatPage {
        rooms,
        next_cursor,
        partial,
    })
}
