//! Opt-in native WhatsApp linked-device session and same-chat message operations.
//!
//! This is separate from the signed Business Cloud API. It does not admit
//! senders, interpret commands, render replies, or dispatch agent work. The host
//! explicitly chooses a private, exclusively used authentication directory,
//! displays QR material privately, and starts the session.

use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, RwLock, watch};
use whatsapp_rust::{
    Jid,
    bot::{Bot, MessageContext},
    download::MediaType,
    transport::{TokioWebSocketTransportFactory, TransportFactory},
    upload::{UploadOptions, UploadResponse},
    wacore::proto_helpers::MessageBuilderExt,
    waproto::whatsapp as wa,
};
use whatsapp_rust_sqlite_storage::SqliteStore;

mod upload_http;
use upload_http::{LinkedDeviceHttp, single_media_upload};

/// A local observation of the running SDK, not evidence of message delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Health {
    AwaitingConnection,
    Connected,
    Stopped,
}

/// Secret pairing material. Do not log, publish, or send this object to chat.
/// It intentionally has no Debug, Display, Clone, or serialization implementation.
pub struct PairingQr {
    svg: String,
    valid_for: Duration,
}

impl PairingQr {
    /// Rendered private QR image, usable only for explicit device linking.
    pub fn svg(&self) -> &str {
        &self.svg
    }

    /// Provider-reported validity from the time the QR was issued.
    pub fn valid_for(&self) -> Duration {
        self.valid_for
    }
}

fn render_qr(code: &str, valid_for: Duration) -> Option<PairingQr> {
    let svg = qrcode::QrCode::new(code.as_bytes())
        .ok()?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(320, 320)
        .build();
    Some(PairingQr { svg, valid_for })
}

/// Redacted failures: never include a filesystem path, QR, or credential.
#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum Error {
    #[error("linked-device state requires a private, exclusively used host directory")]
    InvalidState,
    #[error("linked-device storage could not be opened")]
    Storage,
    #[error("linked-device SDK could not be prepared")]
    Preparation,
}

/// Redacted failures from the reply handle, separate from preparation errors.
#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum ReplyError {
    #[error("linked-device message could not be sent")]
    Send,
    #[error("linked-device message could not be edited")]
    Edit,
    #[error("linked-device media could not be uploaded")]
    Upload,
}

/// Plain text and routing facts; callers must apply their own admission rules.
pub struct TextMessage {
    /// Full chat address, including its provider domain.
    pub chat: String,
    /// The same address without a linked-device suffix.
    pub canonical_chat: String,
    /// Alternate address for the same direct chat, supplied by WhatsApp.
    pub alternate_chat: Option<String>,
    /// User component without a device suffix or domain.
    pub chat_user: String,
    pub sender_user: String,
    pub id: String,
    pub text: String,
    pub from_me: bool,
    pub group: bool,
    pub quote: Option<QuoteTarget>,
}

/// Quoted-message metadata is a correlation hint. Authorize the incoming
/// sender and match the ID against an outstanding prompt in this exact chat.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QuoteTarget {
    SameChat(String),
    /// The quote is malformed, cross-chat, or delivered during offline sync.
    Unusable,
}

/// A live same-self-chat reaction. It conveys routing facts only; the host
/// must correlate the exact target with its own pending one-use control.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reaction {
    pub chat: String,
    pub canonical_chat: String,
    /// Provider-supplied alternate direct-chat address, when available.
    pub alternate_chat: Option<String>,
    pub sender_user: String,
    pub id: String,
    pub target: String,
    pub text: String,
}

type ReactionCallback =
    Arc<dyn Fn(Reaction, Reply) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;
#[derive(Default)]
struct ReactionTracker(std::sync::Mutex<HashMap<(String, String), Instant>>);
impl ReactionTracker {
    fn admit(&self, chat: &str, id: &str) -> bool {
        let Ok(mut seen) = self.0.lock() else {
            return false;
        };
        seen.retain(|_, at| at.elapsed() < Duration::from_secs(600));
        let key = (chat.to_owned(), id.to_owned());
        if seen.len() >= 8192 || seen.contains_key(&key) {
            return false;
        }
        seen.insert(key, Instant::now());
        true
    }
}

fn reaction(context: &MessageContext, tracker: &ReactionTracker) -> Option<Reaction> {
    let info = &context.info;
    let source = &info.source;
    if info.is_offline
        || info.unavailable_request_id.is_some()
        || !source.is_from_me
        || source.is_group
        || source.chat.user != source.sender.user
    {
        return None;
    }
    let valid_id =
        |id: &str| (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic());
    if context.message.conversation.is_some()
        || context.message.extended_text_message.as_option().is_some()
    {
        return None;
    }
    let payload = context.message.reaction_message.as_option()?;
    let key = payload.key.as_option()?;
    let target = key.id.as_deref().filter(|id| valid_id(id))?;
    let same_chat = key.remote_jid.as_deref().is_none_or(|remote| {
        remote
            .parse::<Jid>()
            .is_ok_and(|remote| remote.is_same_chat_as(&source.chat))
    });
    let text = payload.text.as_deref().filter(|text| {
        !text.is_empty() && text.len() <= 32 && !text.chars().any(char::is_control)
    })?;
    if !valid_id(&info.id)
        || !same_chat
        || key.from_me != Some(true)
        || !tracker.admit(&source.chat.to_non_ad_string(), &info.id)
    {
        return None;
    }
    let alternate_chat = source
        .recipient_alt
        .as_ref()
        .filter(|alternate| {
            (source.chat.is_lid() && alternate.is_pn())
                || (source.chat.is_pn() && alternate.is_lid())
        })
        .map(|alternate| alternate.to_non_ad_string());
    Some(Reaction {
        chat: source.chat.to_string(),
        canonical_chat: source.chat.to_non_ad_string(),
        alternate_chat,
        sender_user: source.sender.user.to_string(),
        id: info.id.clone(),
        target: target.into(),
        text: text.into(),
    })
}

async fn dispatch_reaction(
    context: MessageContext,
    tracker: &ReactionTracker,
    callback: &ReactionCallback,
) {
    if let Some(event) = reaction(&context, tracker) {
        callback(event, Reply(context)).await;
    }
}

/// Reply to the original message's chat without exposing the native client.
#[derive(Clone)]
pub struct Reply(MessageContext);

impl Reply {
    /// Send unquoted text to the same chat and return the SDK's outbound message ID.
    pub async fn text(&self, text: &str) -> Result<String, ReplyError> {
        self.0
            .reply(text)
            .await
            .map(|sent| sent.message_id)
            .map_err(|_| ReplyError::Send)
    }

    /// Edit a previously sent message by ID, in the same chat.
    pub async fn edit(&self, message_id: &str, text: &str) -> Result<(), ReplyError> {
        self.0
            .edit_message(message_id, wa::Message::text(text))
            .await
            .map(|_| ())
            .map_err(|_| ReplyError::Edit)
    }

    /// Upload bytes and send them in the same chat. An image MIME type sends an
    /// image; other content sends a document with the supplied filename. An
    /// uncertain upload receipt returns an error without trying another host
    /// or sending a room message.
    pub async fn upload(&self, name: &str, mime: &str, bytes: Vec<u8>) -> Result<(), ReplyError> {
        let image = mime.starts_with("image/");
        let kind = if image {
            MediaType::Image
        } else {
            MediaType::Document
        };
        let uploaded = single_media_upload(self.0.client.upload(bytes, kind, UploadOptions::new()))
            .await
            .map_err(|_| ReplyError::Upload)?;
        self.0
            .send_message(media_message(name, mime, image, uploaded))
            .await
            .map(|_| ())
            .map_err(|_| ReplyError::Send)
    }
}

fn media_message(name: &str, mime: &str, image: bool, uploaded: UploadResponse) -> wa::Message {
    if image {
        wa::Message {
            image_message: wa::message::ImageMessage {
                url: Some(uploaded.url),
                mimetype: Some(mime.into()),
                file_sha256: Some(uploaded.file_sha256.to_vec()),
                file_length: Some(uploaded.file_length),
                media_key: Some(uploaded.media_key.to_vec()),
                file_enc_sha256: Some(uploaded.file_enc_sha256.to_vec()),
                direct_path: Some(uploaded.direct_path),
                media_key_timestamp: Some(uploaded.media_key_timestamp),
                ..Default::default()
            }
            .into(),
            ..Default::default()
        }
    } else {
        wa::Message {
            document_message: wa::message::DocumentMessage {
                url: Some(uploaded.url),
                mimetype: Some(mime.into()),
                file_sha256: Some(uploaded.file_sha256.to_vec()),
                file_length: Some(uploaded.file_length),
                media_key: Some(uploaded.media_key.to_vec()),
                file_enc_sha256: Some(uploaded.file_enc_sha256.to_vec()),
                direct_path: Some(uploaded.direct_path),
                media_key_timestamp: Some(uploaded.media_key_timestamp),
                file_name: Some(name.into()),
                title: Some(name.into()),
                ..Default::default()
            }
            .into(),
            ..Default::default()
        }
    }
}

async fn dispatch_message<F, Fut>(context: MessageContext, receive: F)
where
    F: FnOnce(TextMessage, Reply) -> Fut,
    Fut: Future<Output = ()>,
{
    let extended = context.message.extended_text_message.as_option();
    let Some(text) = context
        .message
        .conversation
        .as_deref()
        .or_else(|| extended.and_then(|text| text.text.as_deref()))
    else {
        return;
    };
    let source = &context.info.source;
    let alternate = if source.is_from_me {
        source.recipient_alt.as_ref()
    } else {
        (source.chat.to_non_ad() == source.sender.to_non_ad())
            .then_some(source.sender_alt.as_ref())
            .flatten()
    };
    let alternate_chat = alternate
        .filter(|alternate| {
            (source.chat.is_lid() && alternate.is_pn())
                || (source.chat.is_pn() && alternate.is_lid())
        })
        .map(|alternate| alternate.to_non_ad_string());
    let message = TextMessage {
        chat: source.chat.to_string(),
        canonical_chat: source.chat.to_non_ad_string(),
        alternate_chat,
        chat_user: source.chat.user.to_string(),
        sender_user: source.sender.user.to_string(),
        id: context.info.id.clone(),
        text: text.to_owned(),
        from_me: source.is_from_me,
        group: source.is_group,
        quote: quote_target(&context),
    };
    receive(message, Reply(context)).await;
}

fn quote_target(context: &MessageContext) -> Option<QuoteTarget> {
    let quote = context
        .message
        .extended_text_message
        .as_option()?
        .context_info
        .as_option()?;
    if quote.stanza_id.is_none() && quote.quoted_message.is_unset() && quote.remote_jid.is_none() {
        return None;
    }
    let info = &context.info;
    let same_chat = quote.remote_jid.as_deref().is_none_or(|remote| {
        remote
            .parse::<Jid>()
            .is_ok_and(|remote| remote.is_same_chat_as(&info.source.chat))
    });
    let valid_id =
        |id: &str| (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic());
    if info.is_offline
        || info.unavailable_request_id.is_some()
        || !valid_id(&info.id)
        || !same_chat
        || quote.quoted_message.is_unset()
        || context.message.conversation.is_some()
    {
        return Some(QuoteTarget::Unusable);
    }
    Some(match quote.stanza_id.as_deref().filter(|id| valid_id(id)) {
        Some(id) => QuoteTarget::SameChat(id.to_owned()),
        None => QuoteTarget::Unusable,
    })
}

/// Opaque, prepared SDK state. No network starts until explicitly run.
pub struct LinkedDevice {
    bot: Bot,
    callbacks: Arc<CallbackGate>,
}

/// Read one invitation using the already linked device. This handle does not
/// keep the SDK alive or obtain a session on its own.
#[cfg(feature = "chat-selection")]
#[derive(Clone)]
pub struct GroupSelector(std::sync::Weak<whatsapp_rust::Client>);

#[cfg(feature = "chat-selection")]
impl GroupSelector {
    /// List groups for this active linked device. Participants, descriptions,
    /// contacts, and chat history are excluded.
    pub async fn discover_chats(
        &self,
        cursor: Option<&crate::chat_selection::discovery::ChatCursor>,
    ) -> Result<
        crate::chat_selection::discovery::ChatPage,
        crate::chat_selection::discovery::DiscoveryError,
    > {
        use crate::chat_selection::discovery::{
            ChatKind, DiscoveredChat, DiscoveryError, whatsapp_after, whatsapp_page,
        };
        use whatsapp_rust::{
            Jid, Server,
            request::InfoQuery,
            wacore::{
                iq::{
                    groups::{GROUP_IQ_NAMESPACE, GroupParticipatingIq, GroupParticipatingRequest},
                    spec::IqSpec,
                },
                protocol::ProtocolNode,
            },
            wacore_binary::NodeContent,
        };
        let after = whatsapp_after(cursor, &self.0)?;
        let client = self
            .0
            .upgrade()
            .filter(|client| client.is_connected() && client.is_logged_in())
            .ok_or(DiscoveryError::LinkedDeviceRequired)?;
        let inventory = GroupParticipatingRequest {
            include_participants: false,
            include_description: false,
        };
        let request = InfoQuery::get(
            GROUP_IQ_NAMESPACE,
            Jid::new("", Server::Group),
            Some(NodeContent::Nodes(vec![inventory.into_node()])),
        );
        let response = tokio::time::timeout(Duration::from_secs(5), client.send_iq(request))
            .await
            .map_err(|_| DiscoveryError::LookupFailed)?
            .map_err(|_| DiscoveryError::LookupFailed)?;
        let groups = GroupParticipatingIq::new()
            .parse_response(response.get())
            .map_err(|_| DiscoveryError::LookupFailed)?
            .groups;
        if groups.len() > 2_000 {
            return Err(DiscoveryError::LookupFailed);
        }
        let rooms = groups
            .into_iter()
            .filter_map(|group| {
                let id = selectable_group(
                    group.id.to_string(),
                    group.is_parent_group,
                    group.is_hidden_group,
                    group.is_suspended,
                )
                .ok()?;
                Some(DiscoveredChat {
                    id,
                    label: crate::bounded_chat_label(Some(group.subject.as_str())),
                    kind: ChatKind::Group,
                })
            })
            .collect();
        Ok(whatsapp_page(rooms, after, &self.0))
    }

    pub(crate) async fn resolve_code(
        &self,
        code: &str,
    ) -> Result<String, crate::chat_selection::SelectionError> {
        use crate::chat_selection::SelectionError;
        let client = self
            .0
            .upgrade()
            .filter(|client| client.is_connected() && client.is_logged_in())
            .ok_or(SelectionError::LinkedDeviceRequired)?;
        let groups = client.groups();
        let result = tokio::time::timeout(Duration::from_secs(5), groups.get_invite_info(code))
            .await
            .map_err(|_| SelectionError::LookupFailed)?
            .map_err(|_| SelectionError::LookupFailed)?;
        selectable_group(
            result.id.to_string(),
            result.is_parent_group,
            result.is_hidden_group,
            result.is_suspended,
        )
    }
}

#[cfg(feature = "chat-selection")]
fn selectable_group(
    id: String,
    parent: bool,
    hidden: bool,
    suspended: bool,
) -> Result<String, crate::chat_selection::SelectionError> {
    use crate::chat_selection::{SelectionError, whatsapp_group_id};
    if parent {
        return Err(SelectionError::AmbiguousInvitation);
    }
    if hidden || suspended || !whatsapp_group_id(&id) {
        return Err(SelectionError::LookupFailed);
    }
    Ok(id)
}

// The SDK dispatches callbacks on detached tasks. Keep text and reactions
// concurrent so that a pending request can still receive an approval.
// Closing the gate cancels host futures and drains all outstanding readers.
struct CallbackGate {
    enabled: watch::Sender<bool>,
    in_flight: RwLock<()>,
    pairing: Mutex<()>,
}

impl CallbackGate {
    fn new() -> Arc<Self> {
        let (enabled, _) = watch::channel(false);
        Arc::new(Self {
            enabled,
            in_flight: RwLock::new(()),
            pairing: Mutex::new(()),
        })
    }

    async fn while_active(&self, callback: impl Future<Output = ()>) {
        let _delivery = self.in_flight.read().await;
        let mut enabled = self.enabled.subscribe();
        if !*enabled.borrow() {
            return;
        }
        tokio::select! {
            biased;
            _ = enabled.wait_for(|enabled| !*enabled) => {},
            _ = callback => {},
        }
    }

    async fn deliver<F, Fut>(&self, code: String, valid_for: Duration, pairing: Arc<F>)
    where
        F: Fn(PairingQr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let _pairing = self.pairing.lock().await;
        self.while_active(async move {
            if let Some(qr) = render_qr(&code, valid_for) {
                pairing(qr).await;
            }
        })
        .await;
    }
}

struct ActiveCallbacks(Arc<CallbackGate>);

impl ActiveCallbacks {
    fn new(gate: Arc<CallbackGate>) -> Self {
        gate.enabled.send_replace(true);
        Self(gate)
    }

    fn disable(&self) {
        self.0.enabled.send_replace(false);
    }

    async fn stop(&self) {
        self.disable();
        let _drained = self.0.in_flight.write().await;
    }
}

impl Drop for ActiveCallbacks {
    fn drop(&mut self) {
        self.disable();
    }
}

impl LinkedDevice {
    /// A read-only capability bound to this prepared session. Resolving an
    /// invitation succeeds only while this device is connected and logged in.
    #[cfg(feature = "chat-selection")]
    pub fn group_selector(&self) -> GroupSelector {
        GroupSelector(Arc::downgrade(&self.bot.client()))
    }
    /// Prepare one local state database in an existing host-approved directory.
    /// All physical ancestors must be owned by root or the current UID and
    /// protected from unrelated writers; root-owned sticky temporary
    /// ancestors are accepted. No account is enrolled by this constructor.
    /// The callback receives secret QR material only if the host subsequently
    /// starts the session. The caller must keep the directory exclusively
    /// assigned to one instance, and must trust root and same-UID processes.
    #[cfg(unix)]
    pub async fn prepare<F, Fut>(directory: &Path, pairing: F) -> Result<Self, Error>
    where
        F: Fn(PairingQr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Self::prepare_inner(
            private_database(directory, StateDirectory::Existing)?,
            pairing,
            None::<fn(TextMessage, Reply) -> std::future::Ready<()>>,
            None,
            TokioWebSocketTransportFactory::new(),
            None,
        )
        .await
    }

    /// Prepare the host's linked-device store and register a text callback.
    /// Missing directories are created privately under trusted ancestors.
    /// Existing directories and files must already pass the private-state checks;
    /// this does not change permissions, populate a second store, or re-pair.
    pub async fn prepare_with_messages<F, Fut, R, Recv>(
        directory: &Path,
        pairing: F,
        receive: R,
    ) -> Result<Self, Error>
    where
        F: Fn(PairingQr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
        R: Fn(TextMessage, Reply) -> Recv + Send + Sync + 'static,
        Recv: Future<Output = ()> + Send + 'static,
    {
        Self::prepare_inner(
            private_database(directory, StateDirectory::Create)?,
            pairing,
            Some(receive),
            None,
            TokioWebSocketTransportFactory::new(),
            None,
        )
        .await
    }

    /// Prepare text and live self-chat reaction callbacks. Reactions are
    /// untrusted observations, never approvals or command authorization.
    pub async fn prepare_with_interactions<F, Fut, R, Recv, Q, React>(
        directory: &Path,
        pairing: F,
        receive: R,
        react: Q,
    ) -> Result<Self, Error>
    where
        F: Fn(PairingQr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
        R: Fn(TextMessage, Reply) -> Recv + Send + Sync + 'static,
        Recv: Future<Output = ()> + Send + 'static,
        Q: Fn(Reaction, Reply) -> React + Send + Sync + 'static,
        React: Future<Output = ()> + Send + 'static,
    {
        let callback: ReactionCallback =
            Arc::new(move |event, reply| Box::pin(react(event, reply)));
        Self::prepare_inner(
            private_database(directory, StateDirectory::Create)?,
            pairing,
            Some(receive),
            Some(callback),
            TokioWebSocketTransportFactory::new(),
            None,
        )
        .await
    }

    #[doc(hidden)]
    pub async fn prepare_loopback_with_interactions<F, Fut, R, Recv, Q, React>(
        directory: &Path,
        pairing: F,
        receive: R,
        react: Q,
        address: std::net::SocketAddr,
    ) -> Result<Self, Error>
    where
        F: Fn(PairingQr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
        R: Fn(TextMessage, Reply) -> Recv + Send + Sync + 'static,
        Recv: Future<Output = ()> + Send + 'static,
        Q: Fn(Reaction, Reply) -> React + Send + Sync + 'static,
        React: Future<Output = ()> + Send + 'static,
    {
        if !address.ip().is_loopback() {
            return Err(Error::Preparation);
        }
        let callback: ReactionCallback =
            Arc::new(move |event, reply| Box::pin(react(event, reply)));
        Self::prepare_inner(
            private_database(directory, StateDirectory::FreshFixture)?,
            pairing,
            Some(receive),
            Some(callback),
            TokioWebSocketTransportFactory::new().with_url(format!("ws://{address}/whatsapp")),
            Some((2, 3000, 0)),
        )
        .await
    }

    /// Exercise a fresh synthetic session against a numeric loopback peer only.
    /// A fixed SDK version avoids remote version discovery.
    #[doc(hidden)]
    pub async fn prepare_loopback<F, Fut, R, Recv>(
        directory: &Path,
        pairing: F,
        receive: R,
        address: std::net::SocketAddr,
    ) -> Result<Self, Error>
    where
        F: Fn(PairingQr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
        R: Fn(TextMessage, Reply) -> Recv + Send + Sync + 'static,
        Recv: Future<Output = ()> + Send + 'static,
    {
        if !address.ip().is_loopback() {
            return Err(Error::Preparation);
        }
        Self::prepare_inner(
            private_database(directory, StateDirectory::FreshFixture)?,
            pairing,
            Some(receive),
            None,
            TokioWebSocketTransportFactory::new().with_url(format!("ws://{address}/whatsapp")),
            Some((2, 3000, 0)),
        )
        .await
    }

    async fn prepare_inner<F, Fut, R, Recv, T>(
        database: PathBuf,
        pairing: F,
        receive: Option<R>,
        react: Option<ReactionCallback>,
        transport: T,
        version: Option<(u32, u32, u32)>,
    ) -> Result<Self, Error>
    where
        F: Fn(PairingQr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
        R: Fn(TextMessage, Reply) -> Recv + Send + Sync + 'static,
        Recv: Future<Output = ()> + Send + 'static,
        T: TransportFactory + 'static,
    {
        let database = database.to_str().ok_or(Error::InvalidState)?;
        let store = SqliteStore::new(database)
            .await
            .map_err(|_| Error::Storage)?;
        let mut builder = Bot::builder()
            .with_backend(store)
            .with_transport_factory(transport)
            .with_http_client(LinkedDeviceHttp::default());
        if let Some(version) = version {
            builder = builder.with_version(version);
        }
        let gate = CallbackGate::new();
        if let Some(receive) = receive {
            let receive = Arc::new(receive);
            let gate = gate.clone();
            builder = builder.on_message(move |context| {
                let receive = receive.clone();
                let gate = gate.clone();
                async move {
                    gate.while_active(dispatch_message(context, move |message, reply| {
                        receive(message, reply)
                    }))
                    .await;
                }
            });
        }
        if let Some(react) = react {
            let gate = gate.clone();
            let tracker = Arc::new(ReactionTracker::default());
            builder = builder.on_message(move |context| {
                let react = react.clone();
                let tracker = tracker.clone();
                let gate = gate.clone();
                async move {
                    gate.while_active(dispatch_reaction(context, &tracker, &react))
                        .await;
                }
            });
        }
        let pairing = Arc::new(pairing);
        let callback_gate = gate.clone();
        let bot = builder
            .on_qr_code(move |code, valid_for| {
                let gate = callback_gate.clone();
                let pairing = pairing.clone();
                async move { gate.deliver(code, valid_for, pairing).await }
            })
            .build()
            .await
            .map_err(|_| Error::Preparation)?;
        Ok(Self {
            bot,
            callbacks: gate,
        })
    }

    /// Explicitly connect the approved linked device. Stop on true or when
    /// the host drops its shutdown sender, flushing the native SDK first.
    /// An initial stop never starts the SDK. Before reporting [`Health::Stopped`],
    /// cancel outstanding pairing, text and reaction callbacks and wait for
    /// their futures to drop. Hosts own any tasks spawned by those callbacks.
    pub async fn run(self, shutdown: watch::Receiver<bool>, observe: impl FnMut(Health)) {
        self.run_inner(shutdown, observe, false).await;
    }

    /// Like [`Self::run`], also report unchanged observations every second so
    /// a host can expire stale health separately from a reported disconnect.
    pub async fn run_with_health_samples(
        self,
        shutdown: watch::Receiver<bool>,
        observe: impl FnMut(Health),
    ) {
        self.run_inner(shutdown, observe, true).await;
    }

    async fn run_inner(
        self,
        mut shutdown: watch::Receiver<bool>,
        mut observe: impl FnMut(Health),
        sample_health: bool,
    ) {
        if *shutdown.borrow() || shutdown.has_changed().is_err() {
            observe(Health::Stopped);
            return;
        }
        observe(Health::AwaitingConnection);
        let active_callbacks = ActiveCallbacks::new(self.callbacks);
        let client = self.bot.client();
        // Drive the SDK on this task rather than waiting on a detached
        // handshake after the host has requested disconnect.
        {
            let running = self.bot.run();
            tokio::pin!(running);
            let mut ticks = tokio::time::interval(Duration::from_secs(1));
            let mut last = Health::AwaitingConnection;
            loop {
                tokio::select! {
                    biased;
                    result = shutdown.changed() => {
                        if result.is_err() || *shutdown.borrow() {
                            active_callbacks.disable();
                            client.disconnect().await;
                            break;
                        }
                    }
                    () = &mut running => break,
                    _ = ticks.tick() => {
                        let state = if client.is_connected() && client.is_logged_in() {
                            Health::Connected
                        } else {
                            Health::AwaitingConnection
                        };
                        if sample_health || state != last {
                            observe(state);
                            last = state;
                        }
                    }
                }
            }
        }
        // The local run future is dropped before reporting Stopped.
        active_callbacks.stop().await;
        observe(Health::Stopped);
    }
}

// The SDK opens SQLite by pathname rather than an already opened directory
// descriptor. Every ancestor must therefore be controlled by the operator
// or root and resist replacement by unrelated accounts. A root-owned sticky
// temporary directory (such as /tmp) is the exception: sticky-bit entry
// ownership prevents another unprivileged account replacing the next
// checked, trusted entry. This is not isolation from root or the same UID.
#[cfg(unix)]
fn trusted_ancestor(uid: u32, mode: u32, owner: u32) -> bool {
    (uid == 0 || uid == owner) && (mode & 0o022 == 0 || (uid == 0 && mode & 0o1000 != 0))
}

#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum StateDirectory {
    Existing,
    Create,
    FreshFixture,
}

#[cfg(unix)]
fn private_database(directory: &Path, setup: StateDirectory) -> Result<PathBuf, Error> {
    use std::{
        fs::{self, DirBuilder, OpenOptions},
        os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        path::Component,
    };

    if directory.as_os_str().is_empty() {
        return Err(Error::InvalidState);
    }
    let directory = if directory.is_absolute() {
        directory.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| Error::InvalidState)?
            .join(directory)
    };
    // SQLite's path semantics admit URI options. Only a normal filesystem
    // path should reach the SDK, with no query or fragment interpretation.
    if directory
        .to_str()
        .is_none_or(|path| path.contains(['?', '#', '\0']))
        || directory
            .components()
            .any(|part| part == Component::ParentDir)
    {
        return Err(Error::InvalidState);
    }

    let owner = rustix::process::geteuid().as_raw();
    let mut current = PathBuf::new();
    for part in directory.components() {
        current.push(part.as_os_str());
        let metadata = match fs::symlink_metadata(&current) {
            Err(error)
                if setup != StateDirectory::Existing
                    && error.kind() == std::io::ErrorKind::NotFound =>
            {
                match DirBuilder::new().mode(0o700).create(&current) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(_) => return Err(Error::Storage),
                }
                fs::symlink_metadata(&current)
            }
            result => result,
        }
        .map_err(|_| Error::InvalidState)?;
        if !metadata.is_dir()
            || metadata.file_type().is_symlink()
            || !trusted_ancestor(metadata.uid(), metadata.mode(), owner)
        {
            return Err(Error::InvalidState);
        }
    }
    let metadata = fs::symlink_metadata(&directory).map_err(|_| Error::InvalidState)?;
    if metadata.uid() != owner || metadata.mode() & 0o777 != 0o700 {
        return Err(Error::InvalidState);
    }

    let check_files = |require_absent: bool| -> Result<(), Error> {
        for name in [
            "whatsapp.db",
            "whatsapp.db-wal",
            "whatsapp.db-shm",
            "whatsapp.db-journal",
            "pairing-qr.svg",
        ] {
            match fs::symlink_metadata(directory.join(name)) {
                Ok(metadata)
                    if !require_absent
                        && metadata.is_file()
                        && metadata.uid() == owner
                        && metadata.nlink() == 1
                        && metadata.mode() & 0o077 == 0 => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(Error::InvalidState),
            }
        }
        Ok(())
    };
    check_files(setup == StateDirectory::FreshFixture)?;
    let database = directory.join("whatsapp.db");
    match OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&database)
    {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if setup == StateDirectory::FreshFixture {
                return Err(Error::InvalidState);
            }
        }
        Err(_) => return Err(Error::Storage),
    }
    check_files(false)?;
    Ok(database)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    fn directory() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().canonicalize().unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        (root, directory)
    }

    #[test]
    fn pairing_qr_is_rendered_without_literal_payload() {
        let qr = render_qr("offline-synthetic-pairing", Duration::from_secs(30)).unwrap();
        assert!(qr.svg().contains("<svg"));
        assert!(!qr.svg().contains("offline-synthetic-pairing"));
        assert_eq!(qr.valid_for(), Duration::from_secs(30));
    }

    #[tokio::test]
    async fn pairing_callback_only_runs_while_host_session_is_active() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let gate = CallbackGate::new();
        let attempts = Arc::new(AtomicUsize::new(0));
        let ended = Arc::new(AtomicUsize::new(0));
        struct Ended(Arc<AtomicUsize>);
        impl Drop for Ended {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let started = Arc::new(tokio::sync::Notify::new());
        let callback = Arc::new({
            let attempts = attempts.clone();
            let ended = ended.clone();
            let started = started.clone();
            move |_qr| {
                let attempts = attempts.clone();
                let ended = ended.clone();
                let started = started.clone();
                async move {
                    let _ended = Ended(ended);
                    attempts.fetch_add(1, Ordering::SeqCst);
                    started.notify_one();
                    std::future::pending::<()>().await;
                }
            }
        });
        gate.deliver(
            "fixture-before-run".into(),
            Duration::from_secs(30),
            callback.clone(),
        )
        .await;
        assert_eq!(attempts.load(Ordering::SeqCst), 0);
        let active = ActiveCallbacks::new(gate.clone());
        let pending = tokio::spawn({
            let gate = gate.clone();
            let callback = callback.clone();
            async move {
                gate.deliver("fixture-active".into(), Duration::from_secs(30), callback)
                    .await
            }
        });
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), active.stop())
            .await
            .unwrap();
        pending.await.unwrap();
        assert_eq!(ended.load(Ordering::SeqCst), 1);
        gate.deliver(
            "fixture-after-stop".into(),
            Duration::from_secs(30),
            callback,
        )
        .await;
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn shutdown_drains_concurrent_text_and_reaction_callbacks_and_rejects_late_work() {
        use whatsapp_rust::wacore::types::message::{MessageInfo, MessageSource};
        let (_root, directory) = directory();
        let device = LinkedDevice::prepare(&directory, |_| async {})
            .await
            .unwrap();
        let info = MessageInfo {
            source: MessageSource {
                chat: "12025550101:2@s.whatsapp.net".parse().unwrap(),
                sender: "12025550101:3@s.whatsapp.net".parse().unwrap(),
                is_from_me: true,
                ..Default::default()
            },
            id: "callback-id".into(),
            ..Default::default()
        };
        let context =
            |message: &wa::Message| MessageContext::from_parts(message, &info, device.bot.client());
        let text = context(&wa::Message::text("waiting"));
        let reaction = context(&wa::Message {
            reaction_message: wa::message::ReactionMessage {
                key: wa::MessageKey {
                    from_me: Some(true),
                    id: Some("approval-id".into()),
                    ..Default::default()
                }
                .into(),
                text: Some("✅".into()),
                ..Default::default()
            }
            .into(),
            ..Default::default()
        });
        let gate = device.callbacks.clone();
        let active = ActiveCallbacks::new(gate.clone());
        // The senders stay alive until their host futures are dropped.
        let (entered, mut started) = tokio::sync::mpsc::unbounded_channel();
        let hold = move || {
            let entered = entered.clone();
            async move {
                let (live, done) = tokio::sync::oneshot::channel::<()>();
                entered.send(done).unwrap();
                std::future::pending::<()>().await;
                drop(live);
            }
        };
        let text_task = tokio::spawn({
            let gate = gate.clone();
            let hold = hold.clone();
            async move {
                gate.while_active(dispatch_message(text, move |_, _| hold()))
                    .await;
            }
        });
        let reaction_task = tokio::spawn({
            let gate = gate.clone();
            let callback: ReactionCallback = Arc::new(move |_, _| Box::pin(hold()));
            async move {
                gate.while_active(dispatch_reaction(
                    reaction,
                    &ReactionTracker::default(),
                    &callback,
                ))
                .await;
            }
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            let mut first = started.recv().await.unwrap();
            let mut second = started.recv().await.unwrap();
            active.stop().await;
            use tokio::sync::oneshot::error::TryRecvError::Closed;
            assert_eq!(first.try_recv(), Err(Closed));
            assert_eq!(second.try_recv(), Err(Closed));
            text_task.await.unwrap();
            reaction_task.await.unwrap();
            gate.while_active(async {
                panic!("late delivery reached host");
            })
            .await;
        })
        .await
        .unwrap();
    }

    #[test]
    fn storage_rejects_missing_shared_and_linked_paths() {
        let (_root, directory) = directory();
        assert_eq!(
            private_database(Path::new(""), StateDirectory::Existing).unwrap_err(),
            Error::InvalidState
        );
        assert_eq!(
            private_database(&directory.join("absent"), StateDirectory::Existing).unwrap_err(),
            Error::InvalidState
        );
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            private_database(&directory, StateDirectory::Existing).unwrap_err(),
            Error::InvalidState
        );
        assert!(!directory.join("whatsapp.db").exists());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let alias = directory.join("alias");
        symlink(&directory, &alias).unwrap();
        assert_eq!(
            private_database(&alias, StateDirectory::Existing).unwrap_err(),
            Error::InvalidState
        );
        let sentinel = directory.join("sentinel");
        fs::write(&sentinel, b"untouched").unwrap();
        fs::set_permissions(&sentinel, fs::Permissions::from_mode(0o600)).unwrap();
        let journal = directory.join("whatsapp.db-wal");
        symlink(&sentinel, &journal).unwrap();
        assert_eq!(
            private_database(&directory, StateDirectory::Existing).unwrap_err(),
            Error::InvalidState
        );
        fs::remove_file(&journal).unwrap();
        fs::hard_link(&sentinel, &journal).unwrap();
        assert_eq!(
            private_database(&directory, StateDirectory::Existing).unwrap_err(),
            Error::InvalidState
        );
        assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
        assert!(!directory.join("whatsapp.db").exists());
    }

    #[test]
    fn ancestor_policy_accepts_only_trusted_owners_and_safe_modes() {
        // Synthetic UID/mode cases: no chown, sudo or foreign directory access.
        let owner = 12001;
        assert!(trusted_ancestor(0, 0o755, owner));
        assert!(trusted_ancestor(owner, 0o700, owner));
        assert!(trusted_ancestor(0, 0o1777, owner));
        assert!(!trusted_ancestor(0, 0o777, owner));
        assert!(!trusted_ancestor(owner, 0o770, owner));
        assert!(!trusted_ancestor(owner, 0o1777, owner));
        assert!(!trusted_ancestor(owner + 1, 0o755, owner));
        assert!(!trusted_ancestor(owner + 1, 0o1777, owner));
    }

    #[tokio::test]
    async fn storage_refuses_replaceable_ancestor_before_sdk_preparation() {
        let (_root, directory) = directory();
        let parent = directory.join("owner-controlled-fixture-parent");
        fs::create_dir(&parent).unwrap();
        let auth = parent.join("private-auth");
        fs::create_dir(&auth).unwrap();
        fs::set_permissions(&auth, fs::Permissions::from_mode(0o700)).unwrap();
        let sentinel = auth.join("fixture-sentinel");
        fs::write(&sentinel, b"unchanged").unwrap();

        for unsafe_mode in [0o777, 0o770] {
            fs::set_permissions(&parent, fs::Permissions::from_mode(unsafe_mode)).unwrap();
            let denied = LinkedDevice::prepare(&auth, |_| async {
                panic!("untrusted parent must not admit QR callback")
            })
            .await;
            assert!(matches!(denied, Err(Error::InvalidState)));
            assert!(!auth.join("whatsapp.db").exists());
            assert_eq!(fs::read(&sentinel).unwrap(), b"unchanged");
        }
        if rustix::process::geteuid().as_raw() != 0 {
            // Sticky protection is not an exception for an ordinary user's
            // writable ancestor, because that owner is not a trusted root.
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o1777)).unwrap();
            assert!(matches!(
                LinkedDevice::prepare(&auth, |_| async {
                    panic!("user-owned sticky parent must not admit pairing")
                })
                .await,
                Err(Error::InvalidState)
            ));
            assert!(!auth.join("whatsapp.db").exists());
        }

        // Positive control: the exact same private directory becomes
        // admissible once its physical ancestor is owner-only.
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        let device =
            LinkedDevice::prepare(&auth, |_| async { panic!("preparation must not pair") })
                .await
                .unwrap();
        drop(device);
        assert!(fs::metadata(auth.join("whatsapp.db")).unwrap().len() > 0);
        assert_eq!(fs::read(&sentinel).unwrap(), b"unchanged");
    }

    #[tokio::test]
    async fn prepare_reopens_native_sqlite_without_network_or_qr_callback() {
        let (_root, directory) = directory();
        for _ in 0..2 {
            let device = LinkedDevice::prepare(&directory, |_| async {
                panic!("preparation never issues a pairing QR")
            })
            .await
            .unwrap();
            drop(device);
            let db = directory.join("whatsapp.db");
            assert!(fs::metadata(&db).unwrap().len() > 0);
            assert_eq!(fs::metadata(&db).unwrap().permissions().mode() & 0o077, 0);
        }
    }

    #[tokio::test]
    async fn linked_session_loads_an_existing_sdk_store_at_the_same_path() {
        use std::os::unix::fs::MetadataExt;
        use whatsapp_rust::wacore::store::Device;

        let (_root, directory) = directory();
        let database = directory.join("whatsapp.db");
        // Seed the same native backend and default slot as the old host code,
        // without starting the SDK or pairing any device.
        let legacy = SqliteStore::new(database.to_str().unwrap()).await.unwrap();
        let mut profile = Device::new();
        profile.pn = Some("12025550101:2@s.whatsapp.net".parse().unwrap());
        legacy
            .save_device_data_for_device(1, &profile)
            .await
            .unwrap();
        drop(legacy);
        fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
        let original = fs::metadata(&database).unwrap();
        let session = LinkedDevice::prepare_with_messages(
            &directory,
            |_| async { panic!("opening persisted state must not pair") },
            |_, _| async { panic!("opening persisted state must not deliver messages") },
        )
        .await
        .unwrap();
        assert_eq!(session.bot.client().pn(), profile.pn);
        assert_eq!(fs::metadata(&database).unwrap().ino(), original.ino());
    }

    #[cfg(feature = "chat-selection")]
    #[tokio::test]
    async fn group_selection_refuses_unavailable_devices_and_binds_pages_to_one_device() {
        use crate::chat_selection::{
            SelectionError,
            discovery::{ChatKind, DiscoveredChat, DiscoveryError, whatsapp_after, whatsapp_page},
        };
        let id = "120363000000012345@g.us".to_string();
        assert_eq!(
            selectable_group(id.clone(), false, false, false),
            Ok(id.clone())
        );
        assert_eq!(
            selectable_group(id.clone(), true, false, false),
            Err(SelectionError::AmbiguousInvitation)
        );
        assert_eq!(
            selectable_group(id.clone(), false, true, false),
            Err(SelectionError::LookupFailed)
        );
        assert_eq!(
            selectable_group(id, false, false, true),
            Err(SelectionError::LookupFailed)
        );

        let (_first_root, first_path) = directory();
        let (_second_root, second_path) = directory();
        let first = LinkedDevice::prepare(&first_path, |_| async {})
            .await
            .unwrap();
        let second = LinkedDevice::prepare(&second_path, |_| async {})
            .await
            .unwrap();
        let first = first.group_selector();
        let second = second.group_selector();
        let inventory = || {
            (1..=25)
                .rev()
                .map(|index| DiscoveredChat {
                    id: format!("12036300000{index:02}@g.us"),
                    label: Some(format!("Group {index}")),
                    kind: ChatKind::Group,
                })
                .collect()
        };
        let first_page = whatsapp_page(inventory(), None, &first.0);
        assert_eq!(first_page.rooms.len(), 24);
        assert!(first_page.partial);
        let cursor = first_page.next_cursor.as_ref();
        let after = whatsapp_after(cursor, &first.0).unwrap();
        let last = whatsapp_page(inventory(), after, &first.0);
        assert_eq!(last.rooms[0].label.as_deref(), Some("Group 25"));
        assert!(last.next_cursor.is_none() && last.partial);
        assert_eq!(
            second.discover_chats(cursor).await.err(),
            Some(DiscoveryError::InvalidCursor)
        );
        assert_eq!(
            first.discover_chats(cursor).await.err(),
            Some(DiscoveryError::LinkedDeviceRequired)
        );
    }

    #[tokio::test]
    async fn loopback_fixtures_cannot_open_existing_linked_state() {
        let (_root, directory) = directory();
        drop(
            LinkedDevice::prepare(&directory, |_| async {})
                .await
                .unwrap(),
        );
        let existing = fs::read(directory.join("whatsapp.db")).unwrap();
        assert!(
            matches!(
                LinkedDevice::prepare_loopback(
                    &directory,
                    |_| async {},
                    |_, _| async {},
                    "127.0.0.1:1".parse().unwrap(),
                )
                .await,
                Err(Error::InvalidState)
            ),
            "fixture accepted a non-fresh store"
        );
        assert_eq!(fs::read(directory.join("whatsapp.db")).unwrap(), existing);
    }

    #[tokio::test]
    async fn linked_message_callback_preserves_sdk_text_and_routing() {
        use whatsapp_rust::{
            wacore::types::message::{MessageInfo, MessageSource},
            waproto::whatsapp as wa,
        };

        let (_root, directory) = directory();
        let device = LinkedDevice::prepare(&directory, |_| async {})
            .await
            .unwrap();
        let info = MessageInfo {
            source: MessageSource {
                chat: "12025550101:2@s.whatsapp.net".parse().unwrap(),
                sender: "12025550101:3@s.whatsapp.net".parse().unwrap(),
                recipient_alt: Some("987654321:6@lid".parse().unwrap()),
                is_from_me: true,
                ..Default::default()
            },
            id: "inbound-fixture-id".into(),
            ..Default::default()
        };
        let extended = |conversation| wa::Message {
            conversation,
            extended_text_message: wa::message::ExtendedTextMessage {
                text: Some("extended text".into()),
                ..Default::default()
            }
            .into(),
            ..Default::default()
        };
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        for message in [
            wa::Message::default(),
            extended(Some(String::new())),
            extended(None),
        ] {
            let sent = sent.clone();
            dispatch_message(
                whatsapp_rust::bot::MessageContext::from_parts(
                    &message,
                    &info,
                    device.bot.client(),
                ),
                move |text, reply| async move {
                    sent.send((text, reply)).unwrap();
                },
            )
            .await;
        }
        let (empty, reply) = received.try_recv().unwrap();
        assert_eq!(empty.text, "");
        assert_eq!(empty.chat, "12025550101:2@s.whatsapp.net");
        assert_eq!(empty.canonical_chat, "12025550101@s.whatsapp.net");
        assert_eq!(empty.alternate_chat.as_deref(), Some("987654321@lid"));
        assert_eq!(empty.chat_user, "12025550101");
        assert_eq!(empty.sender_user, "12025550101");
        assert_eq!(empty.id, "inbound-fixture-id");
        assert!(empty.from_me);
        assert!(!empty.group);
        assert_eq!(empty.quote, None);
        assert_eq!(received.try_recv().unwrap().0.text, "extended text");
        assert!(
            received.try_recv().is_err(),
            "non-text must not invoke the host"
        );

        // Use the SDK without starting a client. Keep its errors redacted.
        assert_eq!(reply.text("never sent").await, Err(ReplyError::Send));
        assert_eq!(
            reply.edit("outbound-fixture-id", "never edited").await,
            Err(ReplyError::Edit)
        );
        assert_eq!(
            reply
                .upload("fixture.txt", "text/plain", b"never uploaded".to_vec())
                .await,
            Err(ReplyError::Upload)
        );
    }

    #[tokio::test]
    async fn linked_text_exposes_only_live_same_chat_quote_targets() {
        use whatsapp_rust::wacore::types::message::{MessageInfo, MessageSource};

        let (_root, directory) = directory();
        let device = LinkedDevice::prepare(&directory, |_| async {})
            .await
            .unwrap();
        let mut info = MessageInfo {
            source: MessageSource {
                chat: "12025550101:2@s.whatsapp.net".parse().unwrap(),
                sender: "12025550101:3@s.whatsapp.net".parse().unwrap(),
                ..Default::default()
            },
            id: "inbound-selection-id".into(),
            ..Default::default()
        };
        let make_quote = |remote: Option<&str>, stanza_id: &str| {
            wa::Message::text_with_context(
                "!pick AB12 2",
                wa::ContextInfo {
                    stanza_id: Some(stanza_id.into()),
                    remote_jid: remote.map(str::to_owned),
                    quoted_message: wa::Message::text("original menu").into(),
                    ..Default::default()
                },
            )
        };
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        for (remote, stanza, offline, expected) in [
            (
                None,
                "menu-id",
                false,
                QuoteTarget::SameChat("menu-id".into()),
            ),
            (
                Some("12025550101:5@s.whatsapp.net"),
                "menu-id",
                false,
                QuoteTarget::SameChat("menu-id".into()),
            ),
            (
                Some("12025550199@s.whatsapp.net"),
                "menu-id",
                false,
                QuoteTarget::Unusable,
            ),
            (Some("invalid"), "menu-id", false, QuoteTarget::Unusable),
            (None, "menu id", false, QuoteTarget::Unusable),
            (None, "menu-id", true, QuoteTarget::Unusable),
        ] {
            info.is_offline = offline;
            let message = make_quote(remote, stanza);
            let sent = sent.clone();
            dispatch_message(
                MessageContext::from_parts(&message, &info, device.bot.client()),
                move |message, _| async move {
                    sent.send(message).unwrap();
                },
            )
            .await;
            let message = received.try_recv().unwrap();
            assert_eq!(message.quote, Some(expected));
            assert_eq!(message.id, "inbound-selection-id");
            assert_eq!(message.sender_user, "12025550101");
            assert_eq!(message.text, "!pick AB12 2");
        }
    }

    #[tokio::test]
    async fn linked_reactions_are_live_same_self_chat_and_deduplicated() {
        use whatsapp_rust::wacore::types::message::{MessageInfo, MessageSource};
        let (_root, directory) = directory();
        let device = LinkedDevice::prepare(&directory, |_| async {})
            .await
            .unwrap();
        let mut info = MessageInfo {
            source: MessageSource {
                chat: "12025550101:2@s.whatsapp.net".parse().unwrap(),
                sender: "12025550101:3@s.whatsapp.net".parse().unwrap(),
                is_from_me: true,
                ..Default::default()
            },
            id: "reaction-id".into(),
            ..Default::default()
        };
        let make = |remote: Option<&str>, from_me: bool, text: &str| wa::Message {
            reaction_message: wa::message::ReactionMessage {
                key: wa::MessageKey {
                    remote_jid: remote.map(str::to_owned),
                    from_me: Some(from_me),
                    id: Some("menu-id".into()),
                    ..Default::default()
                }
                .into(),
                text: Some(text.into()),
                ..Default::default()
            }
            .into(),
            ..Default::default()
        };
        let tracker = ReactionTracker::default();
        let context = |message: &wa::Message, info: &MessageInfo| {
            MessageContext::from_parts(message, info, device.bot.client())
        };
        let valid = make(None, true, "✅");
        info.is_offline = true;
        assert!(reaction(&context(&valid, &info), &tracker).is_none());
        info.is_offline = false;
        info.unavailable_request_id = Some("recovered".into());
        assert!(reaction(&context(&valid, &info), &tracker).is_none());
        info.unavailable_request_id = None;
        assert!(
            reaction(
                &context(&make(Some("12025550199@s.whatsapp.net"), true, "✅"), &info),
                &tracker
            )
            .is_none()
        );
        assert!(reaction(&context(&make(None, false, "✅"), &info), &tracker).is_none());
        assert!(reaction(&context(&make(None, true, ""), &info), &tracker).is_none());
        let mut mixed = valid.clone();
        mixed.conversation = Some("not a reaction-only message".into());
        assert!(reaction(&context(&mixed, &info), &tracker).is_none());
        info.source.is_group = true;
        assert!(reaction(&context(&valid, &info), &tracker).is_none());
        info.source.is_group = false;
        info.source.is_from_me = false;
        assert!(reaction(&context(&valid, &info), &tracker).is_none());
        info.source.is_from_me = true;
        let event = reaction(&context(&valid, &info), &tracker).unwrap();
        assert_eq!(event.target, "menu-id");
        assert_eq!(event.id, "reaction-id");
        assert_eq!(event.sender_user, "12025550101");
        assert_eq!(event.text, "✅");
        assert!(
            reaction(&context(&valid, &info), &tracker).is_none(),
            "replayed event must not be delivered"
        );
        info.id = "fresh-reaction".into();
        assert!(reaction(&context(&valid, &info), &tracker).is_some());
        let tracker = ReactionTracker::default();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let callback: ReactionCallback = Arc::new(move |event, _| {
            let sender = sender.clone();
            Box::pin(async move {
                sender.send(event).unwrap();
            })
        });
        dispatch_reaction(context(&valid, &info), &tracker, &callback).await;
        dispatch_reaction(context(&valid, &info), &tracker, &callback).await;
        info.id = "offline-reaction".into();
        info.is_offline = true;
        dispatch_reaction(context(&valid, &info), &tracker, &callback).await;
        assert_eq!(receiver.try_recv().unwrap().target, "menu-id");
        assert!(
            receiver.try_recv().is_err(),
            "duplicates and offline deliveries must not reach the host"
        );
    }

    #[tokio::test]
    async fn synthetic_sdk_loopback_first_noise_packet_then_stop() {
        let (_root, directory) = directory();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (send, received) = tokio::sync::oneshot::channel();
        let peer = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let frame = socket.next().await.unwrap().unwrap();
            assert!(frame.is_binary() && frame.into_data().len() > 32);
            send.send(()).unwrap();
            while socket.next().await.is_some() {}
        });
        let device = LinkedDevice::prepare_loopback(
            &directory,
            |_| async { panic!("fixture never pairs a real device") },
            |_, _| async { panic!("fixture never receives messages") },
            address,
        )
        .await
        .unwrap();
        let (stop, receiver) = watch::channel(false);
        let health = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = health.clone();
        let task =
            tokio::spawn(device.run(receiver, move |state| observed.lock().unwrap().push(state)));
        tokio::time::timeout(Duration::from_secs(10), received)
            .await
            .unwrap()
            .unwrap();
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(15), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            *health.lock().unwrap(),
            [Health::AwaitingConnection, Health::Stopped]
        );
        // The incomplete server handshake is still held by the fixture;
        // shutdown must close it rather than leave a detached connection.
        tokio::time::timeout(Duration::from_secs(5), peer)
            .await
            .expect("SDK socket was still open after shutdown")
            .unwrap();
        // A stopped session must permit the host to reopen its same state
        // without connecting or issuing a pairing callback.
        let reopened = LinkedDevice::prepare(&directory, |_| async {
            panic!("reopening a stopped fixture must not pair")
        })
        .await
        .unwrap();
        drop(reopened);
    }

    #[tokio::test]
    async fn initial_shutdown_never_connects() {
        let (_root, directory) = directory();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let device = LinkedDevice::prepare_loopback(
            &directory,
            |_| async { panic!("fixture never pairs a real device") },
            |_, _| async { panic!("fixture never receives messages") },
            address,
        )
        .await
        .unwrap();
        let (_stop, receiver) = watch::channel(true);
        let mut observed = Vec::new();
        device.run(receiver, |state| observed.push(state)).await;
        assert_eq!(observed, [Health::Stopped]);
        assert!(
            tokio::time::timeout(Duration::from_millis(150), listener.accept())
                .await
                .is_err()
        );
    }
}
