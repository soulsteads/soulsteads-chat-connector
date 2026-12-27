//! Teams activity transport, with an explicitly separate local Playground mode.
mod auth;
mod choices;
mod controls;
mod slash;
use crate::{
    ChatContext, Destination, Error, Message, Provider, Receipt, Reply,
    TEAMS_TEXT_LIMIT as TEXT_LIMIT, Typing, TypingOutcome, check_text, format::FormattedText, http,
};
pub use auth::TeamsSigningKeys;
pub use choices::{TeamsChoice, TeamsMenu, TeamsPendingControl, TeamsSelection};
use reqwest::{Client, Url, header::HeaderValue};
use serde_json::{Value, json};
pub use slash::{TeamsSlashCommands, TeamsSlashInvocation, TeamsSlashManifest, TeamsSlashScope};
use std::{
    sync::{Arc, RwLock},
    time::Duration,
};

const BODY_LIMIT: usize = 128 * 1024;

pub struct Teams {
    client: Client,
    service: Url,
    bot: String,
    application: Option<String>,
    tenant: String,
    bearer: Option<RwLock<HeaderValue>>,
    binding: Arc<()>,
}

fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && s != "."
        && s != ".."
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'@' | b'.' | b';' | b'=')
        })
}

fn at<'a>(v: &'a Value, name: &str) -> Result<&'a str, Error> {
    v[name].as_str().filter(|s| key(s)).ok_or(Error::Payload)
}

fn service_url(raw: &str) -> Result<Url, Error> {
    if raw.len() > 2048 {
        return Err(Error::Configuration);
    }
    let url = Url::parse(raw).map_err(|_| Error::Configuration)?;
    if !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Configuration);
    }
    Ok(url)
}

fn token_header(token: &str) -> Result<HeaderValue, Error> {
    if token.is_empty()
        || token.len() > 8192
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(Error::Configuration);
    }
    let mut header =
        HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| Error::Configuration)?;
    header.set_sensitive(true);
    Ok(header)
}

impl Teams {
    /// Explicitly configured Microsoft Connector service URL, tenant, bot account
    /// ID and a short-lived token for the Bot Connector API. Refresh this
    /// credential in the host before expiration. Input cannot set the origin.
    pub fn new(
        approved_service_url: &str,
        bot_account: &str,
        application_id: &str,
        tenant: &str,
        connector_token: &str,
    ) -> Result<Self, Error> {
        let service = service_url(approved_service_url)?;
        if service.scheme() != "https" || !key(bot_account) || !key(application_id) || !key(tenant)
        {
            return Err(Error::Configuration);
        }
        let bearer = token_header(connector_token)?;
        Ok(Self {
            client: http::client(Duration::from_secs(12))?,
            service,
            bot: bot_account.into(),
            application: Some(application_id.into()),
            tenant: tenant.into(),
            bearer: Some(RwLock::new(bearer)),
            binding: Arc::new(()),
        })
    }

    /// Replace the host-supplied short-lived Connector token without changing
    /// the installation or invalidating existing exact-post handles.
    pub fn set_connector_token(&self, token: &str) -> Result<(), Error> {
        let mut header = self
            .bearer
            .as_ref()
            .ok_or(Error::Unsupported)?
            .write()
            .map_err(|_| Error::Transport)?;
        *header = token_header(token)?;
        Ok(())
    }

    /// Anonymous, loopback-only simulator transport. There is no credential
    /// argument, no public endpoint, no proxy and no redirect.
    #[cfg(feature = "teams-playground")]
    pub fn playground(raw: &str, bot: &str, tenant: &str) -> Result<Self, Error> {
        let service = service_url(raw)?;
        if service.scheme() != "http"
            || !matches!(service.host_str(), Some("localhost" | "127.0.0.1"))
            || service.port().is_none()
            || !key(bot)
            || !key(tenant)
        {
            return Err(Error::Configuration);
        }
        let client = Client::builder()
            .resolve(
                "localhost",
                ([127, 0, 0, 1], service.port().unwrap_or(80)).into(),
            )
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| Error::Configuration)?;
        Ok(Self {
            client,
            service,
            bot: bot.into(),
            application: None,
            tenant: tenant.into(),
            bearer: None,
            binding: Arc::new(()),
        })
    }

    /// Normalize an activity from the dedicated local-only playground endpoint.
    #[cfg(feature = "teams-playground")]
    pub fn ingest_playground(&self, body: &[u8]) -> Result<Option<Message>, Error> {
        if self.bearer.is_some() {
            return Err(Error::Authentication);
        }
        self.normalize_activity(self.parse(body)?, true)
    }

    /// Verify a production Bot Connector activity and normalize an admitted
    /// text event. The app must still apply actor and conversation access rules.
    pub fn ingest(
        &self,
        keys: &TeamsSigningKeys,
        authorization: &str,
        body: &[u8],
    ) -> Result<Option<Message>, Error> {
        let activity = self.authenticated(keys, authorization, body)?;
        self.normalize_activity(activity, false)
    }

    fn authenticated(
        &self,
        keys: &TeamsSigningKeys,
        authorization: &str,
        body: &[u8],
    ) -> Result<Value, Error> {
        let app_id = self.application.as_deref().ok_or(Error::Authentication)?;
        let activity = self.parse(body)?;
        keys.verify(
            authorization,
            app_id,
            activity["channelId"]
                .as_str()
                .ok_or(Error::Authentication)?,
            activity["serviceUrl"]
                .as_str()
                .ok_or(Error::Authentication)?,
        )?;
        Ok(activity)
    }

    fn parse(&self, body: &[u8]) -> Result<Value, Error> {
        if body.len() > BODY_LIMIT {
            return Err(Error::Payload);
        }
        let a: Value = serde_json::from_slice(body).map_err(|_| Error::Payload)?;
        if a["channelId"] != "msteams"
            || a["recipient"]["id"].as_str() != Some(&self.bot)
            || a["serviceUrl"]
                .as_str()
                .and_then(|url| service_url(url).ok())
                .as_ref()
                != Some(&self.service)
        {
            return Err(Error::WrongDestination);
        }
        let context = &a["channelData"];
        let signed_in_tenant = context["tenant"]["id"].as_str().ok_or(Error::Payload)?;
        if signed_in_tenant != self.tenant
            || a["conversation"]["tenantId"]
                .as_str()
                .is_some_and(|tenant| tenant != self.tenant)
        {
            return Err(Error::WrongDestination);
        }
        Ok(a)
    }

    fn normalize_activity(&self, a: Value, playground: bool) -> Result<Option<Message>, Error> {
        let context = &a["channelData"];
        if a["type"] != "message"
            || !a["value"].is_null()
            || !a["attachments"].as_array().is_none_or(Vec::is_empty)
            || (!a["recipient"]["isTargeted"].is_null() && a["recipient"]["isTargeted"] != false)
        {
            return Ok(None);
        }
        let actor = at(&a["from"], "id")?;
        if actor == self.bot || a["from"]["role"] == "bot" {
            return Ok(None);
        }
        let event = at(&a, "id")?;
        let text = a["text"].as_str().ok_or(Error::Payload)?;
        check_text(text, TEXT_LIMIT)?;
        let scope = a["conversation"]["conversationType"]
            .as_str()
            .ok_or(Error::Payload)?;
        let raw_conversation = at(&a["conversation"], "id")?;
        let (conversation, root, legacy_route) = if playground {
            // The official simulator speaks the original Connector activity API.
            // Do not infer Teams thread parity where it has no root metadata.
            if !matches!(scope, "personal" | "groupChat" | "channel") {
                return Ok(None);
            }
            let root = raw_conversation
                .split_once(";messageid=")
                .map(|(_, root)| root)
                .filter(|s| key(s));
            (raw_conversation, root, true)
        } else {
            let (canonical, required_thread) = match scope {
                "personal" | "groupChat" => (at(&context["chat"], "id")?, false),
                "channel" => (at(&context["channel"], "id")?, true),
                _ => return Ok(None),
            };
            let root = match context["replyChain"]["id"].as_str() {
                Some(s) if key(s) => Some(s),
                Some(_) => return Err(Error::Payload),
                None if !context["replyChain"].is_null() => return Err(Error::Payload),
                None if required_thread || !a["replyToId"].is_null() => {
                    return Err(Error::Unsupported);
                }
                None => None,
            };
            if root == Some(event) && !a["replyToId"].is_null() {
                return Err(Error::Unsupported);
            }
            (canonical, root, false)
        };
        // A top-level Teams activity is its own root. Policy sees Main, but
        // outbound delivery still replies under that provider-confirmed root.
        let thread = root.filter(|root| legacy_route || *root != event);
        let destination = match (legacy_route, root) {
            (false, Some(root)) => Destination::TeamsReplyChain {
                connector: self.binding.clone(),
                root: root.into(),
            },
            _ => Destination::Teams {
                connector: self.binding.clone(),
                legacy_route,
            },
        };
        Ok(Some(Message {
            provider: Provider::Teams,
            event_id: event.into(),
            sender_id: actor.into(),
            conversation_id: conversation.into(),
            thread_id: thread.map(str::to_owned),
            text: text.into(),
            destination: Box::new(destination),
        }))
    }

    fn route<'a>(&self, event: &'a Message) -> Result<(bool, Option<&'a str>), Error> {
        match event.destination.as_ref() {
            Destination::Teams {
                connector,
                legacy_route,
            } if Arc::ptr_eq(connector, &self.binding) => Ok((*legacy_route, None)),
            Destination::TeamsReplyChain { connector, root }
                if Arc::ptr_eq(connector, &self.binding) =>
            {
                Ok((false, Some(root)))
            }
            _ => Err(Error::WrongDestination),
        }
    }

    async fn send(
        &self,
        to: &Message,
        mut value: Value,
        edit: Option<&str>,
        typing: bool,
    ) -> Result<Option<Receipt>, Error> {
        let (legacy, reply_chain) = self.route(to)?;
        let mut url = self.service.clone();
        {
            let mut p = url.path_segments_mut().map_err(|_| Error::Configuration)?;
            p.pop_if_empty()
                .extend(["v3", "conversations", to.conversation_id()]);
            if let Some(id) = edit {
                if !key(id) {
                    return Err(Error::Payload);
                }
                p.extend(["activities", id]);
            } else if let Some(root) = reply_chain {
                p.extend(["replyChains", root]);
            } else {
                p.push("activities");
                if legacy && !typing && matches!(to.context(), ChatContext::Thread(_)) {
                    value["replyToId"] = to.event_id().into();
                }
            }
        }
        value["channelId"] = "msteams".into();
        value["from"] = json!({"id": self.bot});
        value["recipient"] = json!({"id": to.sender_id()});
        value["conversation"] = json!({"id": to.conversation_id()});
        let mut req = if edit.is_some() {
            self.client.put(url)
        } else {
            self.client.post(url)
        }
        .json(&value);
        if let Some(h) = &self.bearer {
            let value = h.read().map_err(|_| Error::Transport)?.clone();
            req = req.header(reqwest::header::AUTHORIZATION, value);
        }
        if typing || edit.is_some() {
            http::checked(req).await?;
            return Ok(None);
        }
        let result = http::body_json(req).await?;
        Ok(Some(Receipt {
            message_id: at(&result, "id")?.into(),
        }))
    }
}

impl Reply for Teams {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        check_text(text, TEXT_LIMIT)?;
        self.send(
            to,
            json!({"type":"message","textFormat":"plain","text":text}),
            None,
            false,
        )
        .await?
        .ok_or(Error::Payload)
    }

    async fn reply_formatted(&self, to: &Message, text: &FormattedText) -> Result<Receipt, Error> {
        if text.provider() != Provider::Teams {
            return Err(Error::WrongDestination);
        }
        check_text(text.body(), TEXT_LIMIT)?;
        self.send(
            to,
            json!({"type":"message","textFormat":"markdown","text":text.body()}),
            None,
            false,
        )
        .await?
        .ok_or(Error::Payload)
    }

    fn supports_edits(&self) -> bool {
        true
    }

    async fn edit_formatted(
        &self,
        to: &Message,
        posted: &crate::PostedReply,
        text: &FormattedText,
    ) -> Result<(), Error> {
        posted.validate(to)?;
        if text.provider() != Provider::Teams {
            return Err(Error::WrongDestination);
        }
        check_text(text.body(), TEXT_LIMIT)?;
        self.send(
            to,
            json!({"type":"message","textFormat":"markdown","text":text.body()}),
            Some(posted.message_id()),
            false,
        )
        .await?;
        Ok(())
    }
}

impl Typing for Teams {
    async fn typing(&self, to: &Message) -> Result<TypingOutcome, Error> {
        self.route(to)?;
        if self.bearer.is_none() {
            return Ok(TypingOutcome::Unsupported);
        }
        self.send(to, json!({"type":"typing"}), None, true).await?;
        Ok(TypingOutcome::Sent)
    }
}

#[cfg(all(test, feature = "teams-playground"))]
#[path = "../tests/unit/teams.rs"]
mod tests;
