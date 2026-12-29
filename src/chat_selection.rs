//! Turn an operator-selected conversation link into a provider room ID.
//!
//! A room ID labels a conversation. Hosts still own sender admission, room
//! membership, review, and applying the ID to their configuration.

use crate::Provider;
use percent_encoding::percent_decode_str;
use url::{Host, Url};

pub mod discovery;
mod lookup;
#[cfg(test)]
mod tests;

const MAX_REFERENCE_LEN: usize = 2_048;
const TELEGRAM_CHANNEL_OFFSET: i64 = 1_000_000_000_000;
const TELEGRAM_CHANNEL_MAX: i64 = 997_852_516_352;
const TELEGRAM_MONOFORUM_MIN: i64 = 1_002_147_483_649;
const TELEGRAM_MONOFORUM_MAX: i64 = 3_000_000_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum SelectionError {
    #[error("Use a chat link or room ID from the selected provider.")]
    InvalidReference,
    #[error(
        "This invitation does not safely identify a single supported chat. Copy the link to the chat itself after opening it in the provider."
    )]
    AmbiguousInvitation,
    #[error("This link is for a different server or workspace than the saved connection.")]
    WrongServer,
    #[error("Save the connector's server and credential before resolving this link.")]
    MissingConnection,
    #[error(
        "Resolve this WhatsApp invitation with the running, linked device, or enter the group ID."
    )]
    LinkedDeviceRequired,
    #[error(
        "The provider could not verify a single accessible chat. Copy its chat or room ID from the provider."
    )]
    LookupFailed,
}

/// Unresolved links can contain private invitation codes. This type has no
/// formatting or serialization implementation. Only persist the resolved ID.
pub struct ChatReference {
    destination: Destination,
}

/// The verified team, channel and thread root for a Mattermost post permalink.
#[derive(Debug, Eq, PartialEq)]
pub struct MattermostThread {
    pub team_id: String,
    pub channel_id: String,
    pub root_id: String,
}

enum Destination {
    Exact(String),
    TelegramUsername(String),
    SlackChannel {
        workspace: SlackWorkspace,
        id: String,
    },
    DiscordChannel {
        guild: String,
        id: String,
    },
    DiscordInvite(String),
    MatrixAlias {
        server: Url,
        alias: String,
    },
    MattermostChannel {
        server: Url,
        team: String,
        name: String,
    },
    MattermostPost {
        server: Url,
        team: String,
        id: String,
    },
    WhatsAppInvite(String),
}

enum SlackWorkspace {
    Id(String),
    Domain(String),
}

impl ChatReference {
    /// Parse a provider chat link or canonical identifier. For Matrix aliases
    /// and Mattermost links, pass the saved homeserver or server base URL.
    /// This method does not access the network.
    pub fn parse(
        provider: Provider,
        input: &str,
        configured_server: Option<&str>,
    ) -> Result<Self, SelectionError> {
        let input = input.trim();
        if input.is_empty()
            || input.len() > MAX_REFERENCE_LEN
            || input
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        {
            return Err(SelectionError::InvalidReference);
        }
        let destination = match provider {
            Provider::Telegram => telegram(input),
            Provider::Slack => slack(input),
            Provider::Discord => discord(input),
            Provider::Matrix => matrix(input, configured_server),
            Provider::Mattermost => mattermost(input, configured_server),
            Provider::WhatsApp => whatsapp(input),
            Provider::Web => Err(SelectionError::InvalidReference),
        }?;
        Ok(Self { destination })
    }

    /// Return an ID encoded directly in the reference. Aliases and links that
    /// require provider verification produce no ID until [`Self::resolve`].
    pub fn exact_id(&self) -> Option<&str> {
        match &self.destination {
            Destination::Exact(id) => Some(id),
            _ => None,
        }
    }

    /// Resolve one ID using read-only calls and the saved connector credential.
    /// Exact IDs are returned locally. Network lookups refuse redirects and
    /// never use a URL or a credential supplied inside the incoming link.
    pub async fn resolve(self, credential: Option<&str>) -> Result<String, SelectionError> {
        lookup::resolve(self.destination, credential, None).await
    }

    /// Resolve a same-site Mattermost post permalink to its exact thread. For
    /// a reply, independently verify the root post belongs to the same channel.
    /// This call cannot grant access. Check all returned IDs against the
    /// authenticated invocation and the host's allowlists before using them.
    pub async fn resolve_mattermost_thread(
        self,
        credential: &str,
    ) -> Result<MattermostThread, SelectionError> {
        lookup::resolve_mattermost_thread(self.destination, credential).await
    }

    /// Resolve a WhatsApp room without starting a new session or joining it.
    #[cfg(all(feature = "whatsapp-linked-device", unix))]
    pub async fn resolve_linked_whatsapp(
        self,
        selector: &crate::whatsapp_linked_device::GroupSelector,
    ) -> Result<String, SelectionError> {
        match self.destination {
            Destination::WhatsAppInvite(code) => selector.resolve_code(&code).await,
            destination => lookup::resolve(destination, None, None).await,
        }
    }
}

fn exact(id: impl Into<String>) -> Result<Destination, SelectionError> {
    Ok(Destination::Exact(id.into()))
}

fn numeric_id(value: &str) -> bool {
    !value.starts_with('0')
        && value.bytes().all(|b| b.is_ascii_digit())
        && value.parse::<u64>().is_ok()
}

fn telegram_chat_id(value: &str) -> bool {
    value.parse::<i64>().is_ok_and(|id| {
        id.to_string() == value
            && (matches!(id, -999_999_999_999..=-1 | 1..=0xff_ffff_ffff)
                || telegram_channel_chat_id(id))
    })
}

fn telegram_channel_chat_id(id: i64) -> bool {
    (-TELEGRAM_CHANNEL_OFFSET)
        .checked_sub(id)
        .is_some_and(valid_telegram_channel)
}

fn valid_telegram_channel(id: i64) -> bool {
    matches!(id, 1..=TELEGRAM_CHANNEL_MAX | TELEGRAM_MONOFORUM_MIN..=TELEGRAM_MONOFORUM_MAX)
}

fn ascii_component(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn parse_url(input: &str) -> Result<Url, SelectionError> {
    let url = Url::parse(input).map_err(|_| SelectionError::InvalidReference)?;
    if !url.username().is_empty() || url.password().is_some() || url.port().is_some_and(|p| p == 0)
    {
        return Err(SelectionError::InvalidReference);
    }
    Ok(url)
}

fn public_url(input: &str) -> Result<Url, SelectionError> {
    let url = parse_url(input)?;
    if url.scheme() != "https" || url.port().is_some() {
        return Err(SelectionError::InvalidReference);
    }
    Ok(url)
}

fn trusted_server(server: Option<&str>) -> Result<Url, SelectionError> {
    let value = server
        .filter(|value| !value.is_empty())
        .ok_or(SelectionError::MissingConnection)?;
    let url = parse_url(value).map_err(|_| SelectionError::MissingConnection)?;
    let loopback = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if url.host().is_none()
        || (url.scheme() != "https" && !(loopback && url.scheme() == "http"))
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(SelectionError::MissingConnection);
    }
    Ok(url)
}

fn path(url: &Url) -> Vec<&str> {
    url.path()
        .trim_end_matches('/')
        .strip_prefix('/')
        .unwrap_or("")
        .split('/')
        .collect()
}

fn decoded(value: &str) -> Result<String, SelectionError> {
    percent_decode_str(value)
        .decode_utf8()
        .map(|value| value.into_owned())
        .map_err(|_| SelectionError::InvalidReference)
}

fn only_query(url: &Url, key: &str) -> Result<String, SelectionError> {
    let mut values = url.query_pairs().filter(|(name, _)| name == key);
    let value = values.next().ok_or(SelectionError::InvalidReference)?.1;
    if values.next().is_some() {
        return Err(SelectionError::InvalidReference);
    }
    Ok(value.into_owned())
}

fn telegram(input: &str) -> Result<Destination, SelectionError> {
    if telegram_chat_id(input) {
        return exact(input);
    }
    let username = |name: &str| {
        (5..=32).contains(&name.len())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && name.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
    };
    let named = |name: &str| {
        if username(name) {
            Ok(Destination::TelegramUsername(name.to_ascii_lowercase()))
        } else {
            Err(SelectionError::InvalidReference)
        }
    };
    if let Some(name) = input.strip_prefix('@') {
        return named(name);
    }
    if input.starts_with("tg://") {
        let url = parse_url(input)?;
        return match (url.host_str(), url.path()) {
            (Some("resolve"), "" | "/") => named(&only_query(&url, "domain")?),
            (Some("join"), "" | "/") => Err(SelectionError::AmbiguousInvitation),
            (Some("privatepost"), "" | "/") => {
                telegram_private_chat(&only_query(&url, "channel")?, &only_query(&url, "post")?)
            }
            _ => Err(SelectionError::InvalidReference),
        };
    }
    let url = public_url(input)?;
    if !matches!(url.host_str(), Some("t.me" | "telegram.me")) || url.fragment().is_some() {
        return Err(SelectionError::InvalidReference);
    }
    match path(&url).as_slice() {
        [first, ..] if first.starts_with('+') || *first == "joinchat" => {
            Err(SelectionError::AmbiguousInvitation)
        }
        ["c", room, messages @ ..]
            if numeric_id(room)
                && (1..=2).contains(&messages.len())
                && messages.iter().all(|id| numeric_id(id)) =>
        {
            telegram_private_chat(room, messages[0])
        }
        ["s", name, message] if numeric_id(message) => named(name),
        [name, tail @ ..] if tail.len() <= 2 && tail.iter().all(|id| numeric_id(id)) => named(name),
        _ => Err(SelectionError::InvalidReference),
    }
}

fn telegram_private_chat(room: &str, post: &str) -> Result<Destination, SelectionError> {
    // https://core.telegram.org/api/bots/ids documents these MTProto identifier
    // ranges and their mapping to the Bot API's negative channel IDs.
    let channel = room
        .parse::<i64>()
        .ok()
        .filter(|id| valid_telegram_channel(*id) && id.to_string() == room && numeric_id(post))
        .ok_or(SelectionError::InvalidReference)?;
    exact((-TELEGRAM_CHANNEL_OFFSET - channel).to_string())
}

fn slack_channel_id(id: &str) -> bool {
    id.starts_with(['C', 'D', 'G'])
        && (2..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn slack(input: &str) -> Result<Destination, SelectionError> {
    if slack_channel_id(input) {
        return exact(input);
    }
    let by_team = |team: &str, id: &str| {
        if !(team.starts_with('T')
            && (2..=64).contains(&team.len())
            && team
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && slack_channel_id(id))
        {
            return Err(SelectionError::InvalidReference);
        }
        Ok(Destination::SlackChannel {
            workspace: SlackWorkspace::Id(team.into()),
            id: id.into(),
        })
    };
    if input.starts_with("slack://") {
        let url = parse_url(input)?;
        if url.host_str() != Some("channel")
            || !matches!(url.path(), "" | "/")
            || url.port().is_some()
        {
            return Err(SelectionError::InvalidReference);
        }
        return by_team(&only_query(&url, "team")?, &only_query(&url, "id")?);
    }
    let url = public_url(input)?;
    let host = url.host_str().ok_or(SelectionError::InvalidReference)?;
    match (host, path(&url).as_slice()) {
        ("join.slack.com", _) | ("app.slack.com", ["shared-invite", ..]) => {
            Err(SelectionError::AmbiguousInvitation)
        }
        ("app.slack.com", ["client", workspace, id]) => by_team(workspace, id),
        (host, ["archives", id, trailing @ ..])
            if host
                .strip_suffix(".enterprise.slack.com")
                .or_else(|| host.strip_suffix(".slack.com"))
                .is_some_and(|label| ascii_component(label, 63))
                && slack_channel_id(id)
                && (trailing.is_empty()
                    || matches!(trailing, [post] if post.strip_prefix('p').is_some_and(numeric_id))) =>
        {
            Ok(Destination::SlackChannel {
                workspace: SlackWorkspace::Domain(host.into()),
                id: (*id).into(),
            })
        }
        _ => Err(SelectionError::InvalidReference),
    }
}

fn discord(input: &str) -> Result<Destination, SelectionError> {
    if numeric_id(input) {
        return exact(input);
    }
    let url = public_url(input)?;
    match (url.host_str(), path(&url).as_slice()) {
        (Some("discord.gg"), [code])
        | (Some("discord.com" | "discordapp.com"), ["invite", code])
            if ascii_component(code, 64) =>
        {
            Ok(Destination::DiscordInvite((*code).into()))
        }
        (
            Some("discord.com" | "discordapp.com" | "canary.discord.com" | "ptb.discord.com"),
            ["channels", guild, id, rest @ ..],
        ) if numeric_id(guild)
            && numeric_id(id)
            && (rest.is_empty() || matches!(rest, [message] if numeric_id(message))) =>
        {
            Ok(Destination::DiscordChannel {
                guild: (*guild).into(),
                id: (*id).into(),
            })
        }
        _ => Err(SelectionError::InvalidReference),
    }
}

fn matrix_id(value: &str, sigil: char) -> bool {
    let Some(local) = value.strip_prefix(sigil) else {
        return false;
    };
    if local.is_empty()
        || local.len() > 1_023
        || local.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#' | '@' | '%')
        })
    {
        return false;
    }
    match local.split_once(':') {
        Some((name, server)) => !name.is_empty() && !server.is_empty(),
        None => sigil == '!',
    }
}

fn matrix(input: &str, server: Option<&str>) -> Result<Destination, SelectionError> {
    let room = if input.starts_with(['!', '#']) {
        input.into()
    } else if let Some(uri) = input.strip_prefix("matrix:") {
        let address = uri.split('?').next().unwrap_or(uri);
        let mut segments = address.split('/');
        let sigil = match segments.next() {
            Some("r" | "room") => '#',
            Some("roomid") => '!',
            _ => return Err(SelectionError::InvalidReference),
        };
        let id = segments.next().ok_or(SelectionError::InvalidReference)?;
        if !valid_event_suffix(segments.collect::<Vec<_>>().as_slice(), Some("e")) {
            return Err(SelectionError::InvalidReference);
        }
        format!("{sigil}{}", decoded(id)?)
    } else {
        let url = public_url(input)?;
        let fragment = url.fragment().ok_or(SelectionError::InvalidReference)?;
        let fragment = fragment.split('?').next().unwrap_or(fragment);
        let prefix = match url.host_str() {
            Some("matrix.to") => "/",
            Some("app.element.io") => "/room/",
            _ => return Err(SelectionError::InvalidReference),
        };
        let address = fragment
            .strip_prefix(prefix)
            .ok_or(SelectionError::InvalidReference)?;
        let mut segments = address.split('/');
        let id = segments.next().ok_or(SelectionError::InvalidReference)?;
        if !valid_event_suffix(segments.collect::<Vec<_>>().as_slice(), None) {
            return Err(SelectionError::InvalidReference);
        }
        decoded(id)?
    };
    if matrix_id(&room, '!') {
        exact(room)
    } else if matrix_id(&room, '#') {
        Ok(Destination::MatrixAlias {
            server: trusted_server(server)?,
            alias: room,
        })
    } else {
        Err(SelectionError::InvalidReference)
    }
}

fn valid_event_suffix(segments: &[&str], marker: Option<&str>) -> bool {
    let event_id =
        |value: &str| !value.is_empty() && decoded(value).is_ok_and(|id| id.starts_with('$'));
    match (marker, segments) {
        (_, []) => true,
        (None, [id]) => event_id(id),
        (Some(expected), [kind, id]) => *kind == expected && !id.is_empty(),
        _ => false,
    }
}

fn mattermost_id(value: &str) -> bool {
    value.len() == 26
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn mattermost(input: &str, configured_server: Option<&str>) -> Result<Destination, SelectionError> {
    if mattermost_id(input) {
        return exact(input);
    }
    let url = parse_url(input)?;
    let server = trusted_server(configured_server)?;
    if url.origin() != server.origin() {
        return Err(SelectionError::WrongServer);
    }
    let base = server.path().trim_end_matches('/');
    let relative = url
        .path()
        .strip_prefix(base)
        .and_then(|path| path.strip_prefix('/'))
        .ok_or(SelectionError::WrongServer)?;
    match relative
        .trim_end_matches('/')
        .split('/')
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["signup_user_complete" | "join", ..] => Err(SelectionError::AmbiguousInvitation),
        [team, "channels", name] if ascii_component(team, 64) && ascii_component(name, 64) => {
            Ok(Destination::MattermostChannel {
                server,
                team: (*team).into(),
                name: (*name).into(),
            })
        }
        [team, "pl", id] if ascii_component(team, 64) && mattermost_id(id) => {
            Ok(Destination::MattermostPost {
                server,
                team: (*team).into(),
                id: (*id).into(),
            })
        }
        _ => Err(SelectionError::InvalidReference),
    }
}

fn whatsapp(input: &str) -> Result<Destination, SelectionError> {
    let phone = |id: &str| numeric_id(id) && id.len() <= 15;
    if phone(input) {
        return exact(format!("{input}@s.whatsapp.net"));
    }
    if whatsapp_chat_id(input) {
        return exact(input);
    }
    let url = if input.starts_with("whatsapp://") {
        parse_url(input)?
    } else {
        public_url(input)?
    };
    let number = match (url.scheme(), url.host_str(), path(&url).as_slice()) {
        ("https", Some("chat.whatsapp.com"), [code]) if ascii_component(code, 64) => {
            return Ok(Destination::WhatsAppInvite((*code).into()));
        }
        ("https", Some("wa.me"), ["message", ..]) => {
            return Err(SelectionError::AmbiguousInvitation);
        }
        ("https", Some("wa.me"), [number]) => (*number).to_owned(),
        ("https", Some("api.whatsapp.com" | "web.whatsapp.com"), ["send"])
        | ("whatsapp", Some("send"), [""]) => only_query(&url, "phone")?,
        _ => return Err(SelectionError::InvalidReference),
    };
    if phone(&number) {
        exact(format!("{number}@s.whatsapp.net"))
    } else {
        Err(SelectionError::InvalidReference)
    }
}

/// Accept the exact canonical form emitted by chat selection and the linked
/// device. Useful when validating a host's saved room allowlist.
pub fn valid_chat_id(provider: Provider, value: &str) -> bool {
    match provider {
        Provider::Telegram => telegram_chat_id(value),
        Provider::Slack => slack_channel_id(value),
        Provider::Discord => numeric_id(value),
        Provider::Matrix => matrix_id(value, '!'),
        Provider::Mattermost => mattermost_id(value),
        Provider::WhatsApp => whatsapp_chat_id(value),
        Provider::Web => false,
    }
}

fn whatsapp_chat_id(input: &str) -> bool {
    input.split_once('@').is_some_and(|(user, domain)| {
        (numeric_id(user) && matches!(domain, "s.whatsapp.net" | "lid"))
            || (domain == "g.us" && whatsapp_group_user(user))
    })
}

fn whatsapp_group_user(id: &str) -> bool {
    numeric_id(id)
        || id
            .split_once('-')
            .is_some_and(|(left, right)| numeric_id(left) && numeric_id(right))
}

#[cfg(all(feature = "whatsapp-linked-device", unix))]
pub(crate) fn whatsapp_group_id(id: &str) -> bool {
    id.strip_suffix("@g.us").is_some_and(whatsapp_group_user)
}
