use super::{
    ChatKind, ChatPage, DiscoveredChat, DiscoveryError, Position, Reader, bounded_rooms, label,
    read,
};
use crate::chat_selection::numeric_id;
use serde_json::Value;

const ADMINISTRATOR: u64 = 1 << 3;
const VIEW_CHANNEL: u64 = 1 << 10;

pub(super) async fn page(
    reader: &Reader<'_>,
    position: Option<&Position>,
) -> Result<ChatPage, DiscoveryError> {
    let (prior_guild, expected_guild, after_room) = match position {
        None => (None, None, None),
        Some(Position::Discord {
            after_guild,
            guild,
            after_room,
        }) => (
            after_guild.as_deref(),
            guild.as_deref(),
            after_room.as_deref(),
        ),
        _ => return Err(DiscoveryError::InvalidCursor),
    };
    let identity = get(reader, &["users", "@me"]).await?;
    let user = identity["id"]
        .as_str()
        .filter(|id| numeric_id(id))
        .filter(|_| identity["bot"] == true)
        .ok_or(DiscoveryError::MissingConnection)?;
    let mut request = reader
        .request(&["api", "v10", "users", "@me", "guilds"], true)?
        .query(&[("limit", "2")]);
    if let Some(after) = prior_guild {
        request = request.query(&[("after", after)]);
    }
    let list = read(request).await?;
    let guilds = list
        .as_array()
        .filter(|list| list.len() <= 2)
        .ok_or(DiscoveryError::LookupFailed)?;
    let mut guilds = guilds
        .iter()
        .map(|guild| {
            let id = guild["id"].as_str().filter(|value| numeric_id(value))?;
            Some((id.parse::<u64>().ok()?, id, guild))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(DiscoveryError::LookupFailed)?;
    guilds.sort_unstable_by_key(|(numeric, _, _)| *numeric);
    let Some(&(numeric, guild, listed_guild)) = guilds.first() else {
        return Ok(ChatPage {
            partial: true,
            ..ChatPage::default()
        });
    };
    let listed_guild_name = label(listed_guild["name"].as_str());
    if prior_guild
        .and_then(|prior| prior.parse::<u64>().ok())
        .is_some_and(|prior| prior >= numeric)
        || guilds.get(1).is_some_and(|(next, _, _)| *next == numeric)
    {
        return Err(DiscoveryError::InvalidCursor);
    }
    if expected_guild.is_some_and(|expected| expected != guild) {
        return Err(DiscoveryError::InvalidCursor);
    }
    let next_guild = (guilds.len() > 1).then(|| {
        reader.cursor(Position::Discord {
            after_guild: Some(guild.to_owned()),
            guild: None,
            after_room: None,
        })
    });
    let mut result = ChatPage {
        next_cursor: next_guild,
        partial: true,
        ..ChatPage::default()
    };
    let (scope, guild_name) = match scope(reader, guild, user).await {
        Ok(scope) => scope,
        Err(_) => return Ok(result),
    };
    let guild_name = guild_name.or(listed_guild_name);
    let channels = get(reader, &["guilds", guild, "channels"]).await;
    let Some(channels) = channels.as_ref().ok().and_then(Value::as_array) else {
        if result.next_cursor.is_some() {
            return Ok(result);
        }
        return Err(DiscoveryError::LookupFailed);
    };
    let candidates = channels
        .iter()
        .filter_map(|channel| {
            let id = channel["id"].as_str().filter(|value| numeric_id(value))?;
            if !matches!(channel["type"].as_u64(), Some(0 | 5))
                || channel.get("guild_id").is_some_and(|id| id != guild)
                || !scope.can_view(channel, guild, user)
            {
                return None;
            }
            let channel_name = label(channel["name"].as_str());
            let label = match (guild_name.as_deref(), channel_name) {
                (Some(guild), Some(channel)) => Some(format!("{guild} • #{channel}")),
                (_, channel) => channel,
            };
            Some(DiscoveredChat {
                id: id.to_owned(),
                label,
                kind: ChatKind::Channel,
            })
        })
        .collect();
    let (rooms, more) = bounded_rooms(candidates, after_room);
    if more {
        result.next_cursor = rooms.last().map(|room| {
            reader.cursor(Position::Discord {
                after_guild: prior_guild.map(str::to_owned),
                guild: Some(guild.to_owned()),
                after_room: Some(room.id.clone()),
            })
        });
    }
    result.rooms = rooms;
    // The ordinary guild list excludes DMs and active/archived threads.
    // Exact supported thread links remain selectable through ChatReference.
    Ok(result)
}

async fn get(reader: &Reader<'_>, suffix: &[&str]) -> Result<Value, DiscoveryError> {
    let mut parts = vec!["api", "v10"];
    parts.extend_from_slice(suffix);
    read(reader.request(&parts, true)?).await
}

struct GuildScope {
    roles: Vec<String>,
    permissions: u64,
    owner: bool,
}

async fn scope(
    reader: &Reader<'_>,
    guild: &str,
    user: &str,
) -> Result<(GuildScope, Option<String>), DiscoveryError> {
    let state = get(reader, &["guilds", guild]).await?;
    if state["id"] != guild {
        return Err(DiscoveryError::LookupFailed);
    }
    let owner = state["owner_id"]
        .as_str()
        .filter(|id| numeric_id(id))
        .ok_or(DiscoveryError::LookupFailed)?
        == user;
    let member = get(reader, &["guilds", guild, "members", user]).await?;
    if member["user"]["id"] != user {
        return Err(DiscoveryError::LookupFailed);
    }
    let mut roles = member["roles"]
        .as_array()
        .ok_or(DiscoveryError::LookupFailed)?
        .iter()
        .map(|role| role.as_str().filter(|id| numeric_id(id)).map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .ok_or(DiscoveryError::LookupFailed)?;
    roles.push(guild.to_owned());
    let guild_roles = state["roles"]
        .as_array()
        .ok_or(DiscoveryError::LookupFailed)?;
    let mut permissions = 0;
    for assigned in &roles {
        let role = guild_roles
            .iter()
            .find(|role| role["id"] == assigned.as_str())
            .ok_or(DiscoveryError::LookupFailed)?;
        permissions |= flags(&role["permissions"]).ok_or(DiscoveryError::LookupFailed)?;
    }
    Ok((
        GuildScope {
            roles,
            permissions,
            owner,
        },
        label(state["name"].as_str()),
    ))
}

fn flags(value: &Value) -> Option<u64> {
    let value = value.as_str()?;
    value
        .parse::<u64>()
        .ok()
        .filter(|flags| flags.to_string() == value)
}

impl GuildScope {
    fn can_view(&self, channel: &Value, guild: &str, user: &str) -> bool {
        self.owner
            || self.permissions & ADMINISTRATOR != 0
            || self
                .channel_permissions(channel, guild, user)
                .is_some_and(|flags| flags & VIEW_CHANNEL != 0)
    }

    fn channel_permissions(&self, channel: &Value, guild: &str, user: &str) -> Option<u64> {
        // Discord applies @everyone, the aggregate of assigned roles, then the
        // member-specific overwrite, in that order. Unknown shapes fail closed.
        let mut allow = [0; 3];
        let mut deny = [0; 3];
        for overwrite in channel["permission_overwrites"].as_array()? {
            let id = overwrite["id"].as_str().filter(|value| numeric_id(value))?;
            let index = match overwrite["type"].as_u64()? {
                0 if id == guild => 0,
                0 if self.roles.iter().any(|role| role == id) => 1,
                1 if id == user => 2,
                0 | 1 => continue,
                _ => return None,
            };
            allow[index] |= flags(&overwrite["allow"])?;
            deny[index] |= flags(&overwrite["deny"])?;
        }
        Some((0..3).fold(self.permissions, |current, index| {
            (current & !deny[index]) | allow[index]
        }))
    }
}
