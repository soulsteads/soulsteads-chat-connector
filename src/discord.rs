//! Discord bot transport. Uses Discord's public Gateway and REST endpoints.
use crate::websocket::{self, Frame, Socket, WebSocketConfig};
use crate::{Destination, Error, Message, Provider, Receipt, Reply, check_text, http};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::mpsc, task::JoinHandle, time::Instant};

mod attachments;
mod choices;
mod commands;
mod host_gateway;
mod host_interactions;
mod host_posts;
pub use choices::{
    ChoiceIntent, ComponentInteraction, DiscordChoice, DiscordChoiceMenu, DiscordChoiceStyle,
    DiscordMenuSpec,
};
pub use commands::{
    ApplicationCommand, GatewayEvent, guild_command_definition, guild_command_registration_id,
};
pub use host_gateway::events::{HostMessage, HostReadyIdentity, HostTypedGatewayEvent};
pub use host_gateway::{
    HostGateway, HostGatewayError, HostGatewayEvent, HostGatewayIdentify, HostGatewayPhase,
    HostGatewaySession, host_gateway_address,
};
pub use host_interactions::dispatch::{
    HostButton, HostInteraction, HostInteractionKind, HostSlashCommand, HostStringSelect,
};
pub use host_interactions::{
    HostCallback, HostInteractionTransport, HostOriginalMessage, private_in,
    valid_interaction_token,
};
pub use host_posts::{HostPost, HostPosts, HostTyping};
mod listener;
mod reactions;
pub(crate) use attachments::DiscordAttachment;
pub use listener::{GapReason, Listener, ListenerError, ListenerEvent};
pub use reactions::{
    DiscordApprovalDecision, DiscordApprovalReaction, DiscordPendingReactionApproval,
};

/// Prepare ordinary host replies within the Discord message budget.
pub fn split_host_reply(text: &str) -> Vec<String> {
    crate::format::split_markdown(text, 1900)
}

const GATEWAY: &str = "wss://gateway.discord.gg/?v=10&encoding=json";
const API: &str = "https://discord.com/api/v10";
const FRAME_LIMIT: usize = 2 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(15);
const QUEUE_CAPACITY: usize = 64;
const DIRECT_MESSAGES: u64 = 1 << 12;
const GUILD_MESSAGES: u64 = 1 << 9;
const GUILD_MESSAGE_REACTIONS: u64 = 1 << 10;
const MESSAGE_CONTENT: u64 = 1 << 15;

/// Use direct messages by default. Reading ordinary server messages requires
/// Discord's Message Content intent to be enabled for the bot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    DirectMessages,
    DirectAndGuildMessages,
}

impl Scope {
    fn intents(self) -> u64 {
        DIRECT_MESSAGES
            | match self {
                Self::DirectMessages => 0,
                Self::DirectAndGuildMessages => GUILD_MESSAGES | MESSAGE_CONTENT,
            }
    }
}

pub struct Discord {
    bot_id: String,
    token: String,
    client: reqwest::Client,
    api: String,
    connection_identity: Arc<()>,
}

impl Discord {
    /// Supply a bot token and the expected bot user ID from your own settings.
    /// The ID is compared with the authenticated READY event before accepting
    /// any message. User account tokens are not supported.
    pub fn new(token: impl Into<String>, bot_id: impl Into<String>) -> Result<Self, Error> {
        let token = token.into();
        let bot_id = bot_id.into();
        if token.is_empty()
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            || !valid_id(&bot_id)
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            bot_id,
            token,
            client: http::client(IO_TIMEOUT)?,
            api: API.into(),
            connection_identity: Arc::new(()),
        })
    }

    /// Resolve the channel kind of a guild message for access checks.
    ///
    /// This is a separate REST read; it never stalls the Gateway heartbeat
    /// or changes the physical reply channel. An error leaves context unknown
    /// and callers must not assume it belongs to the main room.
    pub async fn resolve_context(&self, message: &mut Message) -> Result<(), Error> {
        let Destination::Discord {
            bot,
            channel,
            guild,
            resolved_main,
            parent,
            ..
        } = message.destination.as_mut()
        else {
            return Err(Error::WrongDestination);
        };
        if bot != &self.bot_id {
            return Err(Error::WrongDestination);
        }
        let Some(guild) = guild else {
            return Ok(());
        };
        // Discard any earlier classification before rechecking.
        *resolved_main = false;
        *parent = None;
        message.thread_id = None;
        let mut authorization =
            reqwest::header::HeaderValue::from_str(&format!("Bot {}", self.token))
                .map_err(|_| Error::Configuration)?;
        authorization.set_sensitive(true);
        let value = http::body_json(
            self.client
                .get(format!("{}/channels/{channel}", self.api))
                .header(reqwest::header::AUTHORIZATION, authorization),
        )
        .await?;
        if id(&value["id"]) != Some(channel.as_str())
            || id(&value["guild_id"]) != Some(guild.as_str())
        {
            return Err(Error::Payload);
        }
        match value["type"].as_u64() {
            Some(10..=12) => {
                let room = id(&value["parent_id"])
                    .filter(|p| *p != channel)
                    .ok_or(Error::Payload)?;
                *parent = Some(room.into());
                message.thread_id = Some(channel.clone());
            }
            Some(0 | 2 | 5 | 13) => *resolved_main = true,
            _ => return Err(Error::Unsupported),
        }
        Ok(())
    }

    /// Open a new, unsharded Gateway session. This does not recover missed
    /// events from a previous session. The driver handles heartbeats.
    pub async fn connect(&self, scope: Scope) -> Result<Gateway, Error> {
        self.connect_to(GATEWAY, scope).await
    }

    async fn connect_to(&self, endpoint: &str, scope: Scope) -> Result<Gateway, Error> {
        self.connect_with_commands_to(endpoint, scope, None).await
    }

    /// Open a Gateway that additionally exposes application commands from one
    /// explicitly configured guild. This also exposes message component clicks.
    /// Consume it with Gateway::next_event.
    pub async fn connect_with_guild_commands(
        &self,
        scope: Scope,
        guild_id: &str,
    ) -> Result<Gateway, Error> {
        if !valid_id(guild_id) {
            return Err(Error::Configuration);
        }
        self.connect_with_commands_to(GATEWAY, scope, Some(guild_id))
            .await
    }

    async fn connect_with_commands_to(
        &self,
        endpoint: &str,
        scope: Scope,
        command_guild: Option<&str>,
    ) -> Result<Gateway, Error> {
        self.connect_controls_to(endpoint, scope, command_guild, None)
            .await
    }

    /// Opt into commands/components and/or approval reactions in one guild.
    /// Consume with next_event; reactions never enter next_message.
    pub async fn connect_with_guild_controls(
        &self,
        scope: Scope,
        guild_id: &str,
        commands: bool,
        approval_reactions: bool,
    ) -> Result<Gateway, Error> {
        if !valid_id(guild_id) || !(commands || approval_reactions) {
            return Err(Error::Configuration);
        }
        self.connect_controls_to(
            GATEWAY,
            scope,
            commands.then_some(guild_id),
            approval_reactions.then_some(guild_id),
        )
        .await
    }

    async fn connect_controls_to(
        &self,
        endpoint: &str,
        scope: Scope,
        command_guild: Option<&str>,
        reaction_guild: Option<&str>,
    ) -> Result<Gateway, Error> {
        let (mut socket, interval) = open(endpoint).await?;
        let intents = scope.intents()
            | if reaction_guild.is_some() {
                GUILD_MESSAGE_REACTIONS
            } else {
                0
            };
        transmit(&mut socket, json!({
            "op": 2, "d": {"token": self.token, "intents": intents,
            "properties": {"os": std::env::consts::OS, "browser": "soulsteads-chat", "device": "soulsteads-chat"}}
        })).await?;
        Ok(self.start_driver(
            socket,
            scope,
            interval,
            None,
            command_guild.map(str::to_owned),
            reaction_guild.map(str::to_owned),
        ))
    }

    /// Try to resume with a ticket obtained after draining a disconnected
    /// Gateway. The ticket is tied to this exact connector. Successful dispatch
    /// of RESUME consumes it; failed connection/handshake leaves it available.
    /// Does not fall back to a fresh Identify or retry REST sends.
    pub async fn resume(&self, ticket: &mut ResumeTicket) -> Result<Gateway, Error> {
        self.resume_to(ticket, None).await
    }

    async fn resume_to(
        &self,
        ticket: &mut ResumeTicket,
        endpoint_override: Option<&str>,
    ) -> Result<Gateway, Error> {
        if !Arc::ptr_eq(&self.connection_identity, &ticket.connection_identity) {
            return Err(Error::WrongDestination);
        }
        let checkpoint = ticket.checkpoint.as_ref().ok_or(Error::Configuration)?;
        let endpoint = endpoint_override.unwrap_or(&checkpoint.endpoint);
        let (mut socket, interval) = open(endpoint).await?;
        transmit(
            &mut socket,
            json!({"op": 6, "d": {
                "token": self.token, "session_id": checkpoint.session_id, "seq": checkpoint.sequence
            }}),
        )
        .await?;
        Ok(self.start_driver(
            socket,
            ticket.scope,
            interval,
            ticket.checkpoint.take(),
            ticket.command_guild.clone(),
            ticket.reaction_guild.clone(),
        ))
    }

    fn start_driver(
        &self,
        socket: Socket,
        scope: Scope,
        interval: u64,
        checkpoint: Option<Checkpoint>,
        command_guild: Option<String>,
        reaction_guild: Option<String>,
    ) -> Gateway {
        let (events, inbox) = mpsc::channel(QUEUE_CAPACITY);
        let attempted_resume = checkpoint.is_some();
        let resumed = Arc::new(AtomicBool::new(false));
        let driver_resumed = resumed.clone();
        let bot_id = self.bot_id.clone();
        let identity = self.connection_identity.clone();
        let driver_guild = command_guild.clone();
        let driver_reaction_guild = reaction_guild.clone();
        let driver = tokio::spawn(async move {
            let mut checkpoint = checkpoint;
            let error = drive(
                socket,
                &bot_id,
                scope,
                interval,
                EventSink {
                    events,
                    command_guild: driver_guild,
                    reaction_guild: driver_reaction_guild,
                    identity,
                },
                &mut checkpoint,
                &driver_resumed,
            )
            .await
            .err()
            .unwrap_or(Error::GatewayClosed(None));
            (error, checkpoint)
        });
        Gateway {
            inbox,
            driver: Some(driver),
            recovery: None,
            scope,
            connection_identity: self.connection_identity.clone(),
            attempted_resume,
            resumed,
            command_guild,
            reaction_guild,
        }
    }
}

async fn open(endpoint: &str) -> Result<(Socket, u64), Error> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(FRAME_LIMIT))
        .max_frame_size(Some(FRAME_LIMIT));
    let mut socket = tokio::time::timeout(IO_TIMEOUT, websocket::connect(endpoint, Some(config)))
        .await
        .map_err(|_| Error::GatewayTimeout)?
        .map_err(|_| Error::Transport)?;
    let hello = tokio::time::timeout(IO_TIMEOUT, receive(&mut socket))
        .await
        .map_err(|_| Error::GatewayTimeout)??;
    let interval = hello["d"]["heartbeat_interval"]
        .as_u64()
        .filter(|ms| (1..=300_000).contains(ms))
        .ok_or(Error::Payload)?;
    if hello["op"] != 10 {
        return Err(Error::Payload);
    }
    Ok((socket, interval))
}

struct Checkpoint {
    endpoint: String,
    session_id: String,
    sequence: u64,
}

/// An opaque, in-memory capability for one resume attempt. It is bound to the
/// original Discord instance and is not a restart-safe session store.
pub struct ResumeTicket {
    checkpoint: Option<Checkpoint>,
    connection_identity: Arc<()>,
    scope: Scope,
    command_guild: Option<String>,
    reaction_guild: Option<String>,
}

/// Recommended action once a Gateway has yielded its terminal error.
pub enum Recovery {
    /// Attempt to continue this session using app-owned backoff.
    Resume(ResumeTicket),
    /// Resume is unavailable. Report that events may be missing before
    /// explicitly starting a new session.
    Gap,
    /// Inspect the terminal error; do not blindly reconnect.
    Stop,
}

/// State of replay as reported by Discord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeStatus {
    NotAttempted,
    Replaying,
    Resumed,
}

type Driver = JoinHandle<(Error, Option<Checkpoint>)>;

/// A bounded stream of authenticated Discord messages, ordered by receipt.
/// Retain and process `Message` to reply; treat all its text as untrusted.
pub struct Gateway {
    inbox: mpsc::Receiver<GatewayEvent>,
    driver: Option<Driver>,
    recovery: Option<Recovery>,
    connection_identity: Arc<()>,
    scope: Scope,
    attempted_resume: bool,
    resumed: Arc<AtomicBool>,
    command_guild: Option<String>,
    reaction_guild: Option<String>,
}

impl Gateway {
    /// Wait for the next event. After a terminal error, call `take_recovery`
    /// before dropping this connection. Cancelling the wait does not cancel
    /// the heartbeat driver.
    pub async fn next_message(&mut self) -> Result<Message, Error> {
        loop {
            match self.next_event().await? {
                GatewayEvent::Message(message) => return Ok(message),
                GatewayEvent::ApplicationCommand(_)
                | GatewayEvent::ApprovalReaction(_)
                | GatewayEvent::ComponentInteraction(_) => continue,
            }
        }
    }

    /// Wait for a typed gateway event. Opt-in command clients must use this
    /// rather than next_message, which discards command and reaction interactions.
    pub async fn next_event(&mut self) -> Result<GatewayEvent, Error> {
        if let Some(event) = self.inbox.recv().await {
            return Ok(event);
        }
        if let Some(driver) = &mut self.driver {
            let result = driver.await;
            self.driver = None;
            let (error, checkpoint) = match result {
                Ok(value) => value,
                Err(_) => {
                    self.recovery = Some(Recovery::Stop);
                    return Err(Error::GatewayClosed(None));
                }
            };
            self.recovery = Some(match error {
                Error::Authentication
                | Error::Payload
                | Error::Configuration
                | Error::GatewayClosed(Some(4004 | 4010..=4014)) => Recovery::Stop,
                Error::GatewayClosed(Some(1000 | 1001 | 4003 | 4007 | 4009)) => Recovery::Gap,
                _ => match checkpoint {
                    Some(checkpoint) => Recovery::Resume(ResumeTicket {
                        checkpoint: Some(checkpoint),
                        connection_identity: self.connection_identity.clone(),
                        scope: self.scope,
                        command_guild: self.command_guild.clone(),
                        reaction_guild: self.reaction_guild.clone(),
                    }),
                    None => Recovery::Gap,
                },
            });
            return Err(error);
        }
        Err(Error::GatewayClosed(None))
    }

    /// Take the decision once buffered events have been drained and
    /// `next_message` returns the terminal error. Returns it at most once.
    pub fn take_recovery(&mut self) -> Option<Recovery> {
        self.recovery.take()
    }

    /// While resuming, keep polling `next_message` to drain replayed events.
    /// `Resumed` marks Discord's replay completion, not application delivery.
    pub fn resume_status(&self) -> ResumeStatus {
        if !self.attempted_resume {
            ResumeStatus::NotAttempted
        } else if self.resumed.load(Ordering::Acquire) {
            ResumeStatus::Resumed
        } else {
            ResumeStatus::Replaying
        }
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        if let Some(driver) = &self.driver {
            driver.abort();
        }
    }
}

impl crate::Typing for Discord {
    async fn typing(&self, to: &Message) -> Result<crate::TypingOutcome, Error> {
        let channel = match to.destination.as_ref() {
            Destination::Discord { bot, channel, .. } if bot == &self.bot_id => channel,
            _ => return Err(Error::WrongDestination),
        };
        let mut authorization =
            reqwest::header::HeaderValue::from_str(&format!("Bot {}", self.token))
                .map_err(|_| Error::Configuration)?;
        authorization.set_sensitive(true);
        http::checked(
            self.client
                .post(format!("{}/channels/{channel}/typing", self.api))
                .header(reqwest::header::AUTHORIZATION, authorization),
        )
        .await?;
        Ok(crate::TypingOutcome::Sent)
    }
}

impl Reply for Discord {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        let (channel, message) = match to.destination.as_ref() {
            Destination::Discord {
                bot,
                channel,
                message,
                ..
            } if bot == &self.bot_id => (channel, message),
            _ => return Err(Error::WrongDestination),
        };
        check_text(text, 2000)?;
        let mut authorization =
            reqwest::header::HeaderValue::from_str(&format!("Bot {}", self.token))
                .map_err(|_| Error::Configuration)?;
        authorization.set_sensitive(true);
        let result = http::body_json(
            self.client
                .post(format!("{}/channels/{channel}/messages", self.api))
                .header(reqwest::header::AUTHORIZATION, authorization)
                .json(&json!({
                    "content": text,
                    "flags": 4,
                    "allowed_mentions": {"parse": [], "replied_user": false},
                    "message_reference": {"message_id": message, "channel_id": channel, "fail_if_not_exists": true}
                })),
        )
        .await?;
        let id = id(&result["id"]).ok_or(Error::Payload)?;
        Ok(Receipt {
            message_id: id.into(),
        })
    }

    #[cfg(feature = "formatting")]
    async fn reply_formatted(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        if text.provider() != Provider::Discord {
            return Err(Error::WrongDestination);
        }
        self.reply(to, text.body()).await
    }

    fn supports_edits(&self) -> bool {
        true
    }

    async fn edit_formatted(
        &self,
        to: &Message,
        posted: &crate::PostedReply,
        text: &crate::format::FormattedText,
    ) -> Result<(), Error> {
        posted.validate(to)?;
        let channel = match to.destination.as_ref() {
            Destination::Discord { bot, channel, .. } if bot == &self.bot_id => channel,
            _ => return Err(Error::WrongDestination),
        };
        if text.provider() != Provider::Discord {
            return Err(Error::WrongDestination);
        }
        check_text(text.body(), 2000)?;
        let message = posted.message_id();
        if !valid_id(message) {
            return Err(Error::Payload);
        }
        let mut authorization =
            reqwest::header::HeaderValue::from_str(&format!("Bot {}", self.token))
                .map_err(|_| Error::Configuration)?;
        authorization.set_sensitive(true);
        let result = http::body_json(
            self.client
                .patch(format!(
                    "{}/channels/{channel}/messages/{message}",
                    self.api
                ))
                .header(reqwest::header::AUTHORIZATION, authorization)
                .json(&json!({
                    "content": text.body(),
                    "flags": 4,
                    "allowed_mentions": {"parse": [], "replied_user": false}
                })),
        )
        .await?;
        if id(&result["id"]) != Some(message) || id(&result["channel_id"]) != Some(channel) {
            return Err(Error::Payload);
        }
        Ok(())
    }
}

/// A canonical, positive Discord snowflake supplied as text.
pub fn valid_id(value: &str) -> bool {
    !value.starts_with('0')
        && !value.is_empty()
        && value.bytes().all(|b| b.is_ascii_digit())
        && value.parse::<u64>().is_ok()
}

fn id(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| valid_id(value))
}

fn message(d: &Value, bot_id: &str, scope: Scope) -> Option<Message> {
    if !matches!(d["type"].as_u64(), Some(0 | 19))
        || !d["webhook_id"].is_null()
        || d["author"]["bot"] == true
        || d["author"]["system"] == true
        || (!d["guild_id"].is_null() && scope == Scope::DirectMessages)
    {
        return None;
    }
    let sender = id(&d["author"]["id"])?;
    let channel = id(&d["channel_id"])?;
    let guild = if d["guild_id"].is_null() {
        None
    } else {
        Some(id(&d["guild_id"])?.to_owned())
    };
    let event = id(&d["id"])?;
    let text = d["content"].as_str()?;
    let attachment = d["attachments"]
        .as_array()
        .and_then(|files| files.first())
        .and_then(DiscordAttachment::parse);
    if sender == bot_id || (text.trim().is_empty() && attachment.is_none()) {
        return None;
    }
    Some(Message {
        provider: Provider::Discord,
        event_id: event.into(),
        sender_id: sender.into(),
        conversation_id: channel.into(),
        // Discord threads are themselves channels. MESSAGE_CREATE doesn't
        // distinguish them reliably without a separate channel cache.
        thread_id: None,
        text: text.into(),
        destination: Box::new(Destination::Discord {
            bot: bot_id.into(),
            channel: channel.into(),
            message: event.into(),
            attachment,
            guild,
            resolved_main: false,
            parent: None,
        }),
    })
}

async fn receive(socket: &mut Socket) -> Result<Value, Error> {
    loop {
        match socket.next().await {
            Some(Ok(Frame::Text(text))) => {
                return serde_json::from_str(&text).map_err(|_| Error::Payload);
            }
            Some(Ok(Frame::Close(close))) => {
                return Err(Error::GatewayClosed(close.map(|frame| frame.code.into())));
            }
            Some(Ok(Frame::Ping(_))) => {
                // Tungstenite queued the Pong when reading the Ping.
                tokio::time::timeout(IO_TIMEOUT, socket.flush())
                    .await
                    .map_err(|_| Error::GatewayTimeout)?
                    .map_err(|_| Error::Transport)?;
            }
            Some(Ok(Frame::Pong(_))) => {}
            Some(Ok(_)) => return Err(Error::Payload),
            Some(Err(_)) | None => return Err(Error::GatewayClosed(None)),
        }
    }
}

async fn transmit(socket: &mut Socket, payload: Value) -> Result<(), Error> {
    tokio::time::timeout(
        IO_TIMEOUT,
        socket.send(Frame::Text(payload.to_string().into())),
    )
    .await
    .map_err(|_| Error::GatewayTimeout)?
    .map_err(|_| Error::Transport)
}

// Do not send a bot token to a URL outside Discord's Gateway hosts.
fn resume_endpoint(raw: &str) -> Option<String> {
    let mut endpoint = reqwest::Url::parse(raw).ok()?;
    let host = endpoint.host_str()?;
    let regional = host.strip_suffix(".discord.gg").is_some_and(|subdomain| {
        subdomain.starts_with("gateway-")
            && subdomain
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    if (host != "gateway.discord.gg" && !regional)
        || endpoint.scheme() != "wss"
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.port().is_some()
        || endpoint.path() != "/"
        || endpoint.fragment().is_some()
    {
        return None;
    }
    endpoint.set_query(Some("v=10&encoding=json"));
    Some(endpoint.into())
}

fn ready_checkpoint(data: &Value, sequence: u64) -> Option<Checkpoint> {
    let session_id = data["session_id"]
        .as_str()
        .filter(|id| (1..=256).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic()))?;
    let endpoint = resume_endpoint(data["resume_gateway_url"].as_str()?)?;
    Some(Checkpoint {
        endpoint,
        session_id: session_id.into(),
        sequence,
    })
}

struct EventSink {
    events: mpsc::Sender<GatewayEvent>,
    command_guild: Option<String>,
    reaction_guild: Option<String>,
    identity: Arc<()>,
}

impl EventSink {
    fn send(&self, event: GatewayEvent) -> Result<(), Error> {
        self.events.try_send(event).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => Error::GatewayBackpressure,
            mpsc::error::TrySendError::Closed(_) => Error::GatewayClosed(None),
        })
    }
}

async fn drive(
    mut socket: Socket,
    bot_id: &str,
    scope: Scope,
    interval_ms: u64,
    sink: EventSink,
    checkpoint: &mut Option<Checkpoint>,
    resumed: &AtomicBool,
) -> Result<(), Error> {
    let period = Duration::from_millis(interval_ms);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let jitter = (now.as_nanos() % (u128::from(interval_ms) * 1_000_000)) as u64;
    let mut heartbeats =
        tokio::time::interval_at(Instant::now() + Duration::from_nanos(jitter), period);
    heartbeats.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let ready_deadline = Instant::now() + IO_TIMEOUT;
    let replaying = checkpoint.is_some();
    let mut sequence = checkpoint.as_ref().map(|checkpoint| checkpoint.sequence);
    let (mut ready, mut waiting_for_ack) = (false, false);
    loop {
        tokio::select! {
            _ = sink.events.closed() => return Ok(()),
            _ = tokio::time::sleep_until(ready_deadline), if !ready => return Err(Error::GatewayTimeout),
            _ = heartbeats.tick() => {
                if waiting_for_ack {
                    return Err(Error::GatewayTimeout);
                }
                transmit(&mut socket, json!({"op":1,"d":sequence})).await?;
                waiting_for_ack = true;
            }
            packet = receive(&mut socket) => {
                let packet = packet?;
                match packet["op"].as_u64().ok_or(Error::Payload)? {
                    0 => {
                        let next = packet["s"].as_u64().ok_or(Error::Payload)?;
                        if sequence.is_some_and(|previous| next <= previous) {
                            continue;
                        }
                        match packet["t"].as_str() {
                            Some("READY") if !ready && !replaying => {
                                if id(&packet["d"]["user"]["id"]) != Some(bot_id)
                                    || (sink.reaction_guild.is_some()
                                        && id(&packet["d"]["application"]["id"]) != Some(bot_id))
                                {
                                    return Err(Error::Authentication);
                                }
                                *checkpoint = ready_checkpoint(&packet["d"], next);
                                ready = true;
                            }
                            Some("READY") => {
                                // A fresh session is not a valid answer to RESUME.
                                *checkpoint = None;
                                return Err(Error::GatewayClosed(None));
                            }
                            Some("RESUMED") if replaying => {
                                ready = true;
                                resumed.store(true, Ordering::Release);
                            }
                            Some("MESSAGE_CREATE") if ready || replaying => {
                                if let Some(event) = message(&packet["d"], bot_id, scope) {
                                    sink.send(GatewayEvent::Message(event))?;
                                }
                            }
                            // Replayed commands may already have exceeded Discord's
                            // deadline or run before a disconnect. Never deliver them.
                            Some("INTERACTION_CREATE") if ready => {
                                if let Some(event) = sink.command_guild.as_deref().and_then(|guild| {
                                    commands::parse(&packet["d"], bot_id, guild, &sink.identity)
                                }) {
                                    sink.send(GatewayEvent::ApplicationCommand(event))?;
                                } else if let Some(event) = sink.command_guild.as_deref().and_then(|guild| {
                                    choices::parse(&packet["d"], bot_id, guild, &sink.identity)
                                }) {
                                    sink.send(GatewayEvent::ComponentInteraction(event))?;
                                }
                            }
                            // Historical reactions can have been removed, or the
                            // prompt may have settled. Do not dispatch before resume.
                            Some("MESSAGE_REACTION_ADD") if ready => {
                                if let Some(event) = sink.reaction_guild.as_deref().and_then(|guild| {
                                    reactions::parse(&packet["d"], bot_id, guild, &sink.identity)
                                }) {
                                    sink.send(GatewayEvent::ApprovalReaction(event))?;
                                }
                            }
                            _ => {}
                        }
                        if ready || replaying {
                            // A full queue exits above, retaining the previous
                            // sequence so the unsent event can be replayed.
                            sequence = Some(next);
                            if let Some(checkpoint) = checkpoint.as_mut() {
                                checkpoint.sequence = next;
                            }
                        }
                    }
                    1 => {
                        transmit(&mut socket, json!({"op":1,"d":sequence})).await?;
                        if !waiting_for_ack {
                            // Give an off-cycle heartbeat a full ACK window.
                            // Don't extend a window already waiting on an ACK.
                            heartbeats.reset();
                        }
                        waiting_for_ack = true;
                    }
                    7 => return Err(Error::GatewayClosed(None)),
                    9 => {
                        match packet["d"].as_bool() {
                            Some(true) => {}
                            Some(false) => *checkpoint = None,
                            None => return Err(Error::Payload),
                        }
                        return Err(Error::GatewayClosed(None));
                    }
                    11 => waiting_for_ack = false,
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/discord.rs"]
mod tests;
