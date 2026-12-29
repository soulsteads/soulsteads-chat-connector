//! SDK ownership for host-managed Matrix gateways. This API uses the host's
//! existing SDK SQLite directory, not the dedicated plaintext restore store.
use crate::Error;
use matrix_sdk::{
    Client, Room, RoomState, SessionMeta, SessionTokens,
    attachment::AttachmentConfig,
    authentication::matrix::MatrixSession,
    config::{RequestConfig, SyncSettings},
    event_handler::EventHandlerHandle,
    ruma::{
        api::{
            IncomingResponseExt, OutgoingRequestExt,
            auth_scheme::SendAccessToken,
            client::{
                account::whoami, membership::joined_members, receipt::create_receipt,
                typing::create_typing_event,
            },
            error::FromHttpResponseError,
        },
        events::{
            receipt::ReceiptThread,
            relation::Thread,
            room::message::{MessageType, OriginalSyncRoomMessageEvent, Relation},
        },
        serde::Raw,
    },
    store::{RoomLoadSettings, StateStoreDataKey},
};
// These are the protocol's ID and payload values, not handles into the SDK.
pub use matrix_sdk::ruma::{
    OwnedEventId,
    events::{Mentions, room::message::RoomMessageEventContent},
};
use serde_json::{Value, json};
use std::{fmt, future::Future, path::Path, time::Duration};

mod media;
mod reaction;
pub use media::{MAX_TEXT_FILE_BYTES, RoomFile, TextFileError};
pub use reaction::{RoomReaction, RoomReactionSubscription};

/// Only a token recovered from the host's existing credential store may fall
/// back to password login, and then only for invalid tokens or wrong users.
pub enum SessionToken<'a> {
    Explicit(&'a str),
    Saved(&'a str),
}

/// The host selects credentials and the SDK store path; the Connector neither
/// reads nor writes the host's token file or application state.
pub struct GatewaySettings<'a> {
    pub homeserver: &'a str,
    pub storage: &'a Path,
    pub token: Option<SessionToken<'a>>,
    pub user_id: &'a str,
    pub password: Option<&'a str>,
    pub device_id: Option<&'a str>,
    pub require_encryption: bool,
}

pub struct OpenedGateway {
    pub client: MatrixClient,
    /// Returned only after password login. The host decides how to persist it.
    pub login_token: Option<String>,
}

#[derive(Clone)]
pub struct MatrixClient(Client);

impl fmt::Debug for MatrixClient {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.debug_struct("MatrixClient").finish_non_exhaustive()
    }
}

impl MatrixClient {
    pub fn check_encryption_requirement(required: bool) -> Result<(), Error> {
        if required && !cfg!(feature = "matrix-native-encryption") {
            Err(Error::Unsupported)
        } else {
            Ok(())
        }
    }

    pub async fn open(input: GatewaySettings<'_>) -> Result<OpenedGateway, Error> {
        Self::check_encryption_requirement(input.require_encryption)?;
        std::fs::create_dir_all(input.storage).map_err(|_| Error::Configuration)?;
        let client = Client::builder()
            .homeserver_url(input.homeserver)
            .sqlite_store(input.storage, None)
            // Attachment uploads inherit the client policy and are separate
            // from the idempotent room-event transaction. A lost receipt
            // must not cause another upload or room write inside the SDK.
            .request_config(RequestConfig::new().disable_retry())
            .build()
            .await
            .map_err(|_| Error::Configuration)?;
        if let Some(token) = input.token {
            let (token, explicit) = match token {
                SessionToken::Explicit(token) => (token, true),
                SessionToken::Saved(token) => (token, false),
            };
            match token_identity(&client, token).await? {
                Some(identity)
                    if explicit
                        || input.user_id.is_empty()
                        || identity.user_id.as_str() == input.user_id =>
                {
                    let device_id = identity
                        .device_id
                        .filter(|device| !device.as_str().is_empty())
                        .ok_or(Error::Authentication)?;
                    client
                        .matrix_auth()
                        .restore_session(
                            MatrixSession {
                                meta: SessionMeta {
                                    user_id: identity.user_id,
                                    device_id,
                                },
                                tokens: SessionTokens {
                                    access_token: token.into(),
                                    refresh_token: None,
                                },
                            },
                            RoomLoadSettings::default(),
                        )
                        .await
                        .map_err(|_| Error::Authentication)?;
                    return Ok(OpenedGateway {
                        client: Self(client),
                        login_token: None,
                    });
                }
                _ if explicit => return Err(Error::Authentication),
                _ => {}
            }
        }
        let password = input.password.ok_or(Error::Authentication)?;
        let authentication = client.matrix_auth();
        let mut login = authentication.login_username(input.user_id, password);
        if let Some(device) = input.device_id {
            login = login.device_id(device);
        }
        login.send().await.map_err(|_| Error::Authentication)?;
        let login_token = client.access_token().ok_or(Error::Authentication)?;
        Ok(OpenedGateway {
            client: Self(client),
            login_token: Some(login_token),
        })
    }

    pub fn user_id(&self) -> Option<&str> {
        self.0.user_id().map(|id| id.as_str())
    }

    pub fn device_id(&self) -> Option<&str> {
        self.0.device_id().map(|id| id.as_str())
    }

    pub async fn has_sync_cursor(&self) -> Result<bool, Error> {
        let cursor = self
            .0
            .state_store()
            .get_kv_data(StateStoreDataKey::SyncToken)
            .await
            .map_err(|_| Error::Configuration)?;
        Ok(cursor.and_then(|value| value.into_sync_token()).is_some())
    }

    /// Process one incremental SDK sync using the existing store and filters.
    /// The host owns its shutdown policy and decides which invites to join.
    pub async fn sync_once(&self) -> Result<SyncBatch, Error> {
        let response = self
            .0
            .sync_once(SyncSettings::default())
            .await
            .map_err(|_| Error::Transport)?;
        Ok(SyncBatch {
            next_batch: response.next_batch,
            invited_rooms: response
                .rooms
                .invited
                .into_keys()
                .map(|id| id.to_string())
                .collect(),
        })
    }

    pub async fn join_room(&self, id: &str) -> Result<(), Error> {
        self.0
            .join_room_by_id(id.try_into().map_err(|_| Error::WrongDestination)?)
            .await
            .map_err(|_| Error::Transport)?;
        Ok(())
    }

    pub fn joined_room(&self, id: &str) -> Option<MatrixRoom> {
        let room = self.0.get_room(id.try_into().ok()?)?;
        (room.state() == RoomState::Joined).then_some(MatrixRoom(room))
    }

    /// Observe supported room messages. The registration is removed on drop;
    /// the host still owns sender, room and conversation admission.
    pub fn on_room_message<F, Fut>(&self, handler: F) -> RoomMessageSubscription
    where
        F: Fn(MatrixRoom, RoomMessage) -> Fut + Send + Sync + Clone + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let bot = self.user_id().map(str::to_owned);
        let handle =
            self.0
                .add_event_handler(move |raw: Raw<OriginalSyncRoomMessageEvent>, room: Room| {
                    let handler = handler.clone();
                    let bot = bot.clone();
                    async move {
                        if room.state() == RoomState::Joined
                            && let Some(message) = normalize_room_message(raw, bot.as_deref())
                        {
                            handler(MatrixRoom(room), message).await;
                        }
                    }
                });
        RoomEventSubscription {
            client: self.0.clone(),
            handle: Some(handle),
        }
    }

    pub async fn set_typing(&self, id: &str, typing: bool, timeout_ms: u64) -> Result<(), Error> {
        use create_typing_event::v3::{Request, Typing, TypingInfo};
        let request = Request::new(
            self.0.user_id().ok_or(Error::Authentication)?.to_owned(),
            id.try_into().map_err(|_| Error::WrongDestination)?,
            if typing {
                Typing::Yes(TypingInfo::new(Duration::from_millis(timeout_ms)))
            } else {
                Typing::No
            },
        );
        self.0.send(request).await.map_err(|_| Error::Transport)?;
        Ok(())
    }
}

pub struct SyncBatch {
    pub next_batch: String,
    pub invited_rooms: Vec<String>,
}

pub type RoomMessageSubscription = RoomEventSubscription;

pub struct RoomEventSubscription {
    client: Client,
    handle: Option<EventHandlerHandle>,
}

impl Drop for RoomEventSubscription {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.client.remove_event_handler(handle);
        }
    }
}

pub struct RoomMessage {
    pub event_id: OwnedEventId,
    pub sender: String,
    pub body: String,
    pub thread_root: Option<OwnedEventId>,
    pub explicit_reply: bool,
    pub rich_reply_fallback: bool,
    pub mentioned_bot: bool,
    pub file: Option<RoomFile>,
}

fn normalize_room_message(
    raw: Raw<OriginalSyncRoomMessageEvent>,
    bot: Option<&str>,
) -> Option<RoomMessage> {
    let mut event: Value = serde_json::from_str(raw.json().get()).ok()?;
    if let Some(user_ids) = event
        .pointer_mut("/content/m.mentions/user_ids")
        .and_then(Value::as_array_mut)
    {
        user_ids.retain(|id| {
            id.as_str()
                .is_some_and(|id| id.parse::<matrix_sdk::ruma::OwnedUserId>().is_ok())
        });
    }
    let message: OriginalSyncRoomMessageEvent = serde_json::from_value(event).ok()?;
    let sender = message.sender.to_string();
    if bot == Some(sender.as_str())
        || matches!(&message.content.relates_to, Some(Relation::Replacement(_)))
    {
        return None;
    }
    let body = message.content.body().to_owned();
    let (file, rich_reply_fallback) = match message.content.msgtype {
        MessageType::Text(text) => (
            None,
            text.formatted
                .as_ref()
                .is_some_and(|formatted| formatted.body.starts_with("<mx-reply>")),
        ),
        MessageType::File(file) => (Some(RoomFile(file)), false),
        _ => return None,
    };
    let (thread_root, explicit_reply) = match &message.content.relates_to {
        Some(Relation::Thread(thread)) => (Some(thread.event_id.clone()), !thread.is_falling_back),
        Some(Relation::Reply { .. }) => (None, true),
        _ => (None, false),
    };
    Some(RoomMessage {
        event_id: message.event_id,
        sender,
        body,
        thread_root,
        explicit_reply,
        rich_reply_fallback,
        mentioned_bot: message.content.mentions.as_ref().is_some_and(|mentions| {
            mentions
                .user_ids
                .iter()
                .any(|user| Some(user.as_str()) == bot)
        }),
        file,
    })
}

/// A joined SDK room. Send, edit and upload always use the SDK's native
/// encryption path when built with E2EE, or fail-closed room checks otherwise.
#[derive(Clone)]
pub struct MatrixRoom(Room);

/// A thread root and its distinct client-fallback reply event.
pub struct ThreadReply<'a> {
    pub root: &'a OwnedEventId,
    pub fallback: &'a OwnedEventId,
}

impl ThreadReply<'_> {
    fn relation(&self) -> Thread {
        Thread::plain(self.root.clone(), self.fallback.clone())
    }

    // Edits and attachment extras used this ordering before the SDK serialized
    // them. It is observable when the downstream enables serde's preserve_order.
    fn wire_relation(&self) -> Value {
        json!({
            "rel_type": "m.thread",
            "event_id": self.root,
            "is_falling_back": true,
            "m.in_reply_to": {"event_id": self.fallback}
        })
    }
}

fn replacement_content(
    target: &OwnedEventId,
    content: RoomMessageEventContent,
    thread: Option<ThreadReply<'_>>,
) -> Result<Value, Error> {
    let fallback = format!("* {}", content.body());
    // Ruma's replacement constructor prefixes the HTML as well and strips
    // the nested thread. Keep the established envelope and field ordering.
    let Value::Object(fields) = serde_json::to_value(content).map_err(|_| Error::Payload)? else {
        return Err(Error::Payload);
    };
    let mut new_content = serde_json::Map::new();
    for key in ["msgtype", "body", "m.mentions"] {
        if let Some(value) = fields.get(key) {
            new_content.insert(key.to_owned(), value.clone());
        }
    }
    for (key, value) in fields {
        if key != "m.relates_to" || thread.is_none() {
            new_content.entry(key).or_insert(value);
        }
    }
    if let Some(thread) = thread {
        new_content.insert("m.relates_to".into(), thread.wire_relation());
    }
    let new_content = Value::Object(new_content);
    let mut edit = new_content.clone();
    edit["body"] = fallback.into();
    edit["m.new_content"] = new_content;
    edit["m.relates_to"] = json!({"rel_type":"m.replace","event_id":target});
    Ok(edit)
}

/// Host-provided message content without Matrix SDK types.
pub struct MatrixText<'a> {
    pub body: &'a str,
    pub html: Option<&'a str>,
    pub notice: bool,
    /// Include an explicit empty mentions object.
    pub suppress_mentions: bool,
}

impl MatrixText<'_> {
    fn content(&self) -> RoomMessageEventContent {
        let content = match (self.notice, self.html) {
            (true, Some(html)) => RoomMessageEventContent::notice_html(self.body, html),
            (true, None) => RoomMessageEventContent::notice_plain(self.body),
            (false, Some(html)) => RoomMessageEventContent::text_html(self.body, html),
            (false, None) => RoomMessageEventContent::text_plain(self.body),
        };
        if self.suppress_mentions {
            content.add_mentions(Mentions::new())
        } else {
            content
        }
    }
}

/// Thread IDs are validated before any network operation.
pub struct MatrixTextThread<'a> {
    pub root: &'a str,
    pub fallback: &'a str,
}

fn text_thread(
    thread: Option<MatrixTextThread<'_>>,
) -> Result<Option<(OwnedEventId, OwnedEventId)>, Error> {
    thread
        .map(|thread| {
            Ok((
                thread.root.try_into().map_err(|_| Error::Payload)?,
                thread.fallback.try_into().map_err(|_| Error::Payload)?,
            ))
        })
        .transpose()
}

impl MatrixRoom {
    pub fn room_id(&self) -> &str {
        self.0.room_id().as_str()
    }

    pub fn user_id(&self) -> Option<String> {
        self.0.client().user_id().map(ToString::to_string)
    }

    pub async fn joined_member_count(&self) -> Result<usize, Error> {
        let request = joined_members::v3::Request::new(self.0.room_id().to_owned());
        Ok(self
            .0
            .client()
            .send(request)
            .await
            .map_err(|_| Error::Transport)?
            .joined
            .len())
    }

    /// Guard host admission too, even if the last sync has not seen a change.
    /// With SDK encryption enabled, the SDK itself selects encrypted delivery.
    pub async fn ensure_supported_room(&self) -> Result<(), Error> {
        #[cfg(not(feature = "matrix-native-encryption"))]
        {
            use matrix_sdk::ruma::{
                api::client::state::get_state_event_for_key, events::StateEventType,
            };
            let request = get_state_event_for_key::v3::Request::new(
                self.0.room_id().to_owned(),
                StateEventType::RoomEncryption,
                String::new(),
            );
            let absent = matches!(
                tokio::time::timeout(Duration::from_secs(5), self.0.client().send(request)).await,
                Ok(Err(error)) if error.client_api_error_kind() == Some(&matrix_sdk::ruma::api::error::ErrorKind::NotFound)
            );
            if !absent || self.0.encryption_state().is_encrypted() {
                return Err(Error::Unsupported);
            }
        }
        Ok(())
    }

    /// Send a text or notice through the same encryption and thread checks as `send_message`.
    pub async fn send_text(
        &self,
        text: MatrixText<'_>,
        thread: Option<MatrixTextThread<'_>>,
    ) -> Result<String, Error> {
        let ids = text_thread(thread)?;
        let thread = ids
            .as_ref()
            .map(|(root, fallback)| ThreadReply { root, fallback });
        Ok(self.send_message(text.content(), thread).await?.to_string())
    }

    /// Replace a text or notice, retaining an optional host-selected thread.
    pub async fn edit_text(
        &self,
        target: &str,
        text: MatrixText<'_>,
        thread: Option<MatrixTextThread<'_>>,
    ) -> Result<(), Error> {
        let target = target.try_into().map_err(|_| Error::Payload)?;
        let ids = text_thread(thread)?;
        let thread = ids
            .as_ref()
            .map(|(root, fallback)| ThreadReply { root, fallback });
        self.edit_message(&target, text.content(), thread).await
    }

    pub async fn send_message(
        &self,
        mut content: RoomMessageEventContent,
        thread: Option<ThreadReply<'_>>,
    ) -> Result<OwnedEventId, Error> {
        if let Some(thread) = thread {
            content.relates_to = Some(Relation::Thread(thread.relation()));
        }
        self.ensure_supported_room().await?;
        Ok(self
            .0
            .send(content)
            .await
            .map_err(|_| Error::Transport)?
            .response
            .event_id)
    }

    /// Replace a message, optionally retaining the host-selected thread and
    /// fallback inside the new content. The outer relation always replaces `target`.
    pub async fn edit_message(
        &self,
        target: &OwnedEventId,
        content: RoomMessageEventContent,
        thread: Option<ThreadReply<'_>>,
    ) -> Result<(), Error> {
        let edit = replacement_content(target, content, thread)?;
        self.ensure_supported_room().await?;
        self.0
            .send_raw("m.room.message", edit)
            .await
            .map_err(|_| Error::Transport)?;
        Ok(())
    }

    pub async fn send_attachment(
        &self,
        name: &str,
        mime: &str,
        bytes: Vec<u8>,
        thread: Option<ThreadReply<'_>>,
    ) -> Result<OwnedEventId, Error> {
        let mime = mime.parse().map_err(|_| Error::Payload)?;
        let mut config = AttachmentConfig::new();
        if let Some(thread) = thread {
            config = config.extra_content(Some(
                [("m.relates_to".into(), thread.wire_relation())]
                    .into_iter()
                    .collect(),
            ));
        }
        self.ensure_supported_room().await?;
        Ok(self
            .0
            .send_attachment(name, &mime, bytes, config)
            .await
            .map_err(|_| Error::Transport)?
            .event_id)
    }

    pub async fn read_receipt(&self, id: &OwnedEventId) -> Result<(), Error> {
        self.0
            .send_single_receipt(
                create_receipt::v3::ReceiptType::Read,
                ReceiptThread::Unthreaded,
                id.clone(),
            )
            .await
            .map_err(|_| Error::Transport)?;
        Ok(())
    }
}

async fn token_identity(
    client: &Client,
    token: &str,
) -> Result<Option<whoami::v3::Response>, Error> {
    let versions = tokio::time::timeout(Duration::from_secs(10), client.supported_versions())
        .await
        .map_err(|_| Error::Transport)?
        .map_err(|_| Error::Transport)?;
    let request = whoami::v3::Request::new()
        .try_into_http_request::<Vec<u8>>(
            client.homeserver().as_str(),
            SendAccessToken::Always(token),
            std::borrow::Cow::Borrowed(&versions),
        )
        .map_err(|_| Error::Configuration)?;
    // Preserve the host adapter's WebPKI trust configuration for this separate
    // pre-authentication request; the SDK keeps its own client for sync/sends.
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| Error::Configuration)?;
    let mut request = reqwest::Request::try_from(request).map_err(|_| Error::Configuration)?;
    if let Some(header) = request
        .headers_mut()
        .get_mut(reqwest::header::AUTHORIZATION)
    {
        header.set_sensitive(true);
    }
    let mut response = http.execute(request).await.map_err(|_| Error::Transport)?;
    let status = response.status();
    if status.is_redirection() {
        return Err(Error::Rejected(status.as_u16()));
    }
    const MAX_IDENTITY_RESPONSE: usize = 64 * 1024;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
        if body.len().saturating_add(chunk.len()) > MAX_IDENTITY_RESPONSE {
            return Err(Error::Payload);
        }
        body.extend_from_slice(&chunk);
    }
    let response = http::Response::builder()
        .status(status)
        .body(body.as_slice())
        .map_err(|_| Error::Payload)?;
    match whoami::v3::Response::try_from_http_response(response) {
        Ok(identity) => Ok(Some(identity)),
        Err(FromHttpResponseError::Server(error)) => {
            if error.error_kind().is_some_and(|kind| {
                matches!(
                    kind.errcode().as_str(),
                    "M_UNKNOWN_TOKEN" | "M_MISSING_TOKEN"
                )
            }) {
                Ok(None)
            } else {
                Err(Error::Rejected(status.as_u16()))
            }
        }
        Err(_) => Err(Error::Payload),
    }
}

#[cfg(test)]
mod tests;
