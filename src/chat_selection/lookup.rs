use super::{
    Destination, MattermostThread, SelectionError, SlackWorkspace, matrix_id, mattermost_id,
    numeric_id, telegram_channel_chat_id,
};
use reqwest::{Client, Method};
use serde_json::{Value, json};
use std::time::Duration;
use url::Url;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LOOKUP_BODY: usize = 64 * 1024;

pub(super) async fn resolve(
    destination: Destination,
    credential: Option<&str>,
    fixture_origin: Option<&str>,
) -> Result<String, SelectionError> {
    match destination {
        Destination::Exact(id) => return Ok(id),
        Destination::WhatsAppInvite(code) => {
            drop(code);
            return Err(SelectionError::LinkedDeviceRequired);
        }
        _ => {}
    }
    let lookup = Lookup::new(credential)?;
    tokio::time::timeout(LOOKUP_TIMEOUT, lookup.run(destination, fixture_origin))
        .await
        .map_err(|_| SelectionError::LookupFailed)?
}

pub(super) async fn resolve_mattermost_thread(
    destination: Destination,
    credential: &str,
) -> Result<MattermostThread, SelectionError> {
    let Destination::MattermostPost { server, team, id } = destination else {
        return Err(SelectionError::InvalidReference);
    };
    let lookup = Lookup::new(Some(credential))?;
    tokio::time::timeout(LOOKUP_TIMEOUT, async {
        let post = lookup.mattermost_post(&server, &team, &id).await?;
        let Some(team_id) = post
            .team_id
            .filter(|_| post.team_name.as_deref() == Some(team.as_str()))
        else {
            return Err(SelectionError::WrongServer);
        };
        let root_id = match post.root_id.as_deref() {
            Some("") => id,
            Some(root) if mattermost_id(root) && root != id => {
                let found = lookup
                    .get(api(server, &["api", "v4", "posts", root])?)
                    .await?;
                if found["id"].as_str() != Some(root)
                    || found["channel_id"].as_str() != Some(post.channel_id.as_str())
                    || found["root_id"].as_str() != Some("")
                {
                    return Err(SelectionError::LookupFailed);
                }
                root.to_owned()
            }
            _ => return Err(SelectionError::LookupFailed),
        };
        Ok(MattermostThread {
            team_id,
            channel_id: post.channel_id,
            root_id,
        })
    })
    .await
    .map_err(|_| SelectionError::LookupFailed)?
}

struct Lookup<'a> {
    client: Client,
    credential: &'a str,
}

struct MattermostPost {
    team_id: Option<String>,
    team_name: Option<String>,
    channel_id: String,
    root_id: Option<String>,
}

impl<'a> Lookup<'a> {
    fn new(credential: Option<&'a str>) -> Result<Self, SelectionError> {
        let credential = credential
            .filter(|value| !value.is_empty() && !value.contains("{env:"))
            .ok_or(SelectionError::MissingConnection)?;
        let client = crate::http::request_client(Duration::from_secs(5), false)
            .map_err(|_| SelectionError::LookupFailed)?;
        Ok(Self { client, credential })
    }

    async fn run(
        &self,
        destination: Destination,
        fixture_origin: Option<&str>,
    ) -> Result<String, SelectionError> {
        match destination {
            Destination::Exact(id) => Ok(id),
            Destination::WhatsAppInvite(_) => Err(SelectionError::LinkedDeviceRequired),
            Destination::TelegramUsername(username) => {
                let base = fixed_base("https://api.telegram.org", fixture_origin)?;
                self.telegram(base, &username).await
            }
            Destination::SlackChannel { workspace, id } => {
                let base = fixed_base("https://slack.com", fixture_origin)?;
                self.slack(base, workspace, &id).await
            }
            Destination::DiscordChannel { guild, id } => {
                let base = fixed_base("https://discord.com", fixture_origin)?;
                self.discord(&base, &guild, &id).await
            }
            Destination::DiscordInvite(code) => {
                let base = fixed_base("https://discord.com", fixture_origin)?;
                let invite = self.discord_get(&base, &["invites", &code]).await?;
                if invite["code"].as_str() != Some(&code) {
                    return Err(SelectionError::LookupFailed);
                }
                let guild = string_id(&invite["guild"]["id"], numeric_id)?;
                let id = string_id(&invite["channel"]["id"], numeric_id)?;
                self.discord(&base, guild, id).await
            }
            Destination::MatrixAlias { server, alias } => {
                let url = api(
                    server,
                    &["_matrix", "client", "v3", "directory", "room", &alias],
                )?;
                let room = self.get(url).await?;
                string_id(&room["room_id"], |id| matrix_id(id, '!')).map(str::to_owned)
            }
            Destination::MattermostChannel { server, team, name } => {
                let url = api(
                    server,
                    &[
                        "api", "v4", "teams", "name", &team, "channels", "name", &name,
                    ],
                )?;
                let channel = self.get(url).await?;
                if channel["name"].as_str() != Some(&name) {
                    return Err(SelectionError::LookupFailed);
                }
                string_id(&channel["id"], mattermost_id).map(str::to_owned)
            }
            Destination::MattermostPost { server, team, id } => self
                .mattermost_post(&server, &team, &id)
                .await
                .map(|post| post.channel_id),
        }
    }

    async fn mattermost_post(
        &self,
        server: &Url,
        team: &str,
        id: &str,
    ) -> Result<MattermostPost, SelectionError> {
        let post = self
            .get(api(server.clone(), &["api", "v4", "posts", id])?)
            .await?;
        if post["id"].as_str() != Some(id) {
            return Err(SelectionError::LookupFailed);
        }
        let channel_id = string_id(&post["channel_id"], mattermost_id)?;
        let channel = self
            .get(api(server.clone(), &["api", "v4", "channels", channel_id])?)
            .await?;
        if channel["id"].as_str() != Some(channel_id) {
            return Err(SelectionError::WrongServer);
        }
        let (team_id, team_name) = match (channel["type"].as_str(), channel["team_id"].as_str()) {
            (Some("D" | "G"), Some("")) => (None, None),
            (Some("D" | "G"), _) | (_, None | Some("")) => return Err(SelectionError::WrongServer),
            (_, Some(channel_team)) => {
                let team = self
                    .get(api(server.clone(), &["api", "v4", "teams", "name", team])?)
                    .await?;
                let team_id = string_id(&team["id"], mattermost_id)?;
                if channel_team != team_id {
                    return Err(SelectionError::WrongServer);
                }
                (
                    Some(team_id.to_owned()),
                    team["name"].as_str().map(str::to_owned),
                )
            }
        };
        Ok(MattermostPost {
            team_id,
            team_name,
            channel_id: channel_id.to_owned(),
            root_id: post["root_id"].as_str().map(str::to_owned),
        })
    }

    async fn telegram(&self, origin: Url, username: &str) -> Result<String, SelectionError> {
        if !crate::bot_http::valid_telegram_token(self.credential) {
            return Err(SelectionError::MissingConnection);
        }
        let url = api(origin, &[&format!("bot{}", self.credential), "getChat"])?;
        let response = read(
            self.client
                .post(url)
                .json(&json!({"chat_id": format!("@{username}")})),
        )
        .await?;
        let room = &response["result"];
        let matches_username = room["username"]
            .as_str()
            .into_iter()
            .chain(
                room["active_usernames"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
            .any(|active| active.eq_ignore_ascii_case(username));
        if response["ok"] != true
            || !matches_username
            || !matches!(
                room["type"].as_str(),
                Some("supergroup" | "channel" | "group")
            )
        {
            return Err(SelectionError::LookupFailed);
        }
        room["id"]
            .as_i64()
            .filter(|id| match room["type"].as_str() {
                Some("group") => (-999_999_999_999..0).contains(id),
                _ => telegram_channel_chat_id(*id),
            })
            .map(|id| id.to_string())
            .ok_or(SelectionError::LookupFailed)
    }

    async fn slack(
        &self,
        origin: Url,
        workspace: SlackWorkspace,
        id: &str,
    ) -> Result<String, SelectionError> {
        let auth = read(
            self.client
                .post(api(origin.clone(), &["api", "auth.test"])?)
                .bearer_auth(self.credential),
        )
        .await?;
        if auth["ok"] != true || !auth["user_id"].as_str().is_some_and(|id| !id.is_empty()) {
            return Err(SelectionError::LookupFailed);
        }
        let matches = match workspace {
            SlackWorkspace::Id(team) => auth["team_id"].as_str() == Some(&team),
            SlackWorkspace::Domain(domain) => auth["url"]
                .as_str()
                .and_then(|url| Url::parse(url).ok())
                .is_some_and(|url| url.scheme() == "https" && url.host_str() == Some(&domain)),
        };
        if !matches {
            return Err(SelectionError::WrongServer);
        }
        let url = api(origin, &["api", "conversations.info"])?;
        let response = read(
            self.client
                .get(url)
                .bearer_auth(self.credential)
                .query(&[("channel", id)]),
        )
        .await?;
        let channel = &response["channel"];
        if response["ok"] != true
            || channel["id"].as_str() != Some(id)
            || channel["is_archived"] == true
        {
            return Err(SelectionError::LookupFailed);
        }
        Ok(id.to_owned())
    }

    async fn discord(&self, base: &Url, guild: &str, id: &str) -> Result<String, SelectionError> {
        let room = self.discord_get(base, &["channels", id]).await?;
        if room["id"].as_str() != Some(id) || room["guild_id"].as_str() != Some(guild) {
            return Err(SelectionError::WrongServer);
        }
        if !matches!(room["type"].as_u64(), Some(0 | 5 | 10..=12)) {
            return Err(SelectionError::LookupFailed);
        }
        Ok(id.to_owned())
    }

    async fn discord_get(&self, base: &Url, suffix: &[&str]) -> Result<Value, SelectionError> {
        let mut parts = vec!["api", "v10"];
        parts.extend_from_slice(suffix);
        let url = api(base.clone(), &parts)?;
        read(self.client.request(Method::GET, url).header(
            reqwest::header::AUTHORIZATION,
            format!("Bot {}", self.credential),
        ))
        .await
    }

    async fn get(&self, url: Url) -> Result<Value, SelectionError> {
        read(self.client.get(url).bearer_auth(self.credential)).await
    }
}

fn fixed_base(origin: &str, fixture: Option<&str>) -> Result<Url, SelectionError> {
    Url::parse(fixture.unwrap_or(origin)).map_err(|_| SelectionError::LookupFailed)
}

fn api(mut base: Url, parts: &[&str]) -> Result<Url, SelectionError> {
    base.path_segments_mut()
        .map_err(|_| SelectionError::LookupFailed)?
        .pop_if_empty()
        .extend(parts.iter().copied());
    Ok(base)
}

async fn read(request: reqwest::RequestBuilder) -> Result<Value, SelectionError> {
    crate::http::body_json_with_limit(request, MAX_LOOKUP_BODY)
        .await
        .map_err(|_| SelectionError::LookupFailed)
}

fn string_id(value: &Value, valid: impl FnOnce(&str) -> bool) -> Result<&str, SelectionError> {
    let value = value.as_str().ok_or(SelectionError::LookupFailed)?;
    if !valid(value) {
        return Err(SelectionError::LookupFailed);
    }
    Ok(value)
}
