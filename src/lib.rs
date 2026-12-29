//! Independent chat transports. The caller decides who is allowed to invoke its
//! app, persists deduplication state, and handles credentials.
#![forbid(unsafe_code)]
use std::future::Future;

pub mod access;
#[cfg(feature = "formatting")]
pub mod activity;
mod attachment;
#[cfg(feature = "bot-http")]
pub mod bot_http;
pub mod chat_choice;
#[cfg(feature = "chat-selection")]
pub mod chat_selection;
pub mod commands;
pub use attachment::{Attachment, AttachmentInfo, MAX_ATTACHMENT_BYTES};
#[cfg(feature = "formatting")]
pub use attachment::{AttachmentChat, AttachmentFuture};

#[cfg(feature = "formatting")]
mod chat;
#[cfg(feature = "formatting")]
pub use chat::{Chat, ChatOperation};
#[cfg(feature = "formatting")]
mod turn;
#[cfg(feature = "acp")]
pub use turn::AcpToolPreview;
#[cfg(feature = "formatting")]
pub use turn::{AgentEvent, PostedReply, ToolDisplay, ToolUpdate, Turn, TurnDelivery};
#[cfg(feature = "formatting")]
pub mod format;

#[cfg(feature = "discord")]
pub mod discord;
#[cfg(any(
    feature = "chat-selection",
    feature = "discord",
    feature = "slack",
    feature = "telegram",
    feature = "mattermost",
    feature = "matrix",
    feature = "whatsapp"
))]
mod http;
#[cfg(feature = "matrix")]
pub mod matrix;
#[cfg(any(
    all(feature = "matrix-native", unix),
    feature = "matrix-native-gateway"
))]
pub mod matrix_native;
#[cfg(feature = "matrix-typing")]
pub mod matrix_typing;
#[cfg(feature = "mattermost")]
pub mod mattermost;
#[cfg(feature = "slack")]
pub mod slack;
#[cfg(feature = "telegram")]
pub mod telegram;
#[cfg(all(
    test,
    any(
        feature = "discord",
        feature = "slack",
        feature = "telegram",
        feature = "matrix",
        feature = "mattermost",
        feature = "whatsapp"
    )
))]
#[path = "../tests/unit/support.rs"]
mod test_support;
#[cfg(feature = "web")]
pub mod web;
#[cfg(feature = "websocket")]
pub mod websocket;
#[cfg(feature = "whatsapp")]
pub mod whatsapp;
#[cfg(all(feature = "whatsapp-linked-device", unix))]
pub mod whatsapp_linked_device;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Provider {
    Telegram,
    Slack,
    Discord,
    Mattermost,
    Matrix,
    WhatsApp,
    Web,
}

/// Context where an incoming message actually appeared. Separate from the
/// reply anchor: e.g. Slack can reply in a thread from a main-channel event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ChatContext<'a> {
    Main,
    Thread(&'a str),
    /// The connector has not established the channel's type.
    Unknown,
}

/// A human-authored text event, with its original reply destination attached.
/// Treat the sender, conversation, and text as external input. Provider
/// authentication does not mean the author is allowed to invoke your app.
#[derive(Clone, Debug)]
pub struct Message {
    provider: Provider,
    event_id: String,
    sender_id: String,
    conversation_id: String,
    thread_id: Option<String>,
    text: String,
    #[cfg(any(
        feature = "discord",
        feature = "slack",
        feature = "telegram",
        feature = "mattermost",
        feature = "matrix",
        feature = "whatsapp",
        feature = "web"
    ))]
    destination: Box<Destination>,
}

#[cfg(any(
    feature = "discord",
    feature = "slack",
    feature = "telegram",
    feature = "mattermost",
    feature = "matrix",
    feature = "whatsapp",
    feature = "web"
))]
#[derive(Clone, Debug)]
enum Destination {
    #[cfg(feature = "web")]
    Web {
        session: std::sync::Arc<()>,
        attachment: Option<Attachment>,
    },
    #[cfg(feature = "mattermost")]
    Mattermost {
        origin: String,
        bot: String,
        channel: String,
        root: String,
        attachment: Option<crate::mattermost::MattermostAttachment>,
    },
    #[cfg(feature = "matrix")]
    Matrix {
        connector: std::sync::Arc<()>,
        room: String,
        event: String,
        thread: Option<String>,
        attachment: Option<crate::matrix::MatrixAttachment>,
    },
    #[cfg(feature = "whatsapp")]
    WhatsApp {
        account: String,
        phone: String,
        contact: String,
        message: String,
        attachment: Option<crate::whatsapp::WhatsAppAttachment>,
    },
    #[cfg(feature = "discord")]
    Discord {
        bot: String,
        channel: String,
        message: String,
        attachment: Option<crate::discord::DiscordAttachment>,
        guild: Option<String>,
        resolved_main: bool,
        parent: Option<String>,
    },
    #[cfg(feature = "telegram")]
    Telegram {
        bot: String,
        chat: i64,
        message: i64,
        topic: Option<i64>,
        attachment: Option<crate::telegram::TelegramAttachment>,
        mentions: crate::telegram::MentionMetadata,
    },
    #[cfg(feature = "slack")]
    Slack {
        team: String,
        app: String,
        channel: String,
        root: String,
        thread_reply: bool,
        attachment: Option<crate::slack::SlackAttachment>,
    },
}

impl Message {
    /// The first supported file, if one accompanied this message. No download
    /// happens here; authorize the caller before fetching the bytes.
    pub fn attachment(&self) -> Option<AttachmentInfo> {
        #[cfg(any(
            feature = "web",
            feature = "telegram",
            feature = "slack",
            feature = "discord",
            feature = "matrix",
            feature = "mattermost",
            feature = "whatsapp"
        ))]
        match self.destination.as_ref() {
            #[cfg(feature = "web")]
            Destination::Web { attachment, .. } => attachment.as_ref().map(Attachment::info),
            #[cfg(feature = "telegram")]
            Destination::Telegram { attachment, .. } => attachment
                .as_ref()
                .map(crate::telegram::TelegramAttachment::info),
            #[cfg(feature = "slack")]
            Destination::Slack { attachment, .. } => {
                attachment.as_ref().map(crate::slack::SlackAttachment::info)
            }
            #[cfg(feature = "discord")]
            Destination::Discord { attachment, .. } => attachment
                .as_ref()
                .map(crate::discord::DiscordAttachment::info),
            #[cfg(feature = "matrix")]
            Destination::Matrix { attachment, .. } => attachment
                .as_ref()
                .map(crate::matrix::MatrixAttachment::info),
            #[cfg(feature = "mattermost")]
            Destination::Mattermost { attachment, .. } => attachment
                .as_ref()
                .map(crate::mattermost::MattermostAttachment::info),
            #[cfg(feature = "whatsapp")]
            Destination::WhatsApp { attachment, .. } => attachment
                .as_ref()
                .map(crate::whatsapp::WhatsAppAttachment::info),
        }
        #[cfg(not(any(
            feature = "web",
            feature = "telegram",
            feature = "slack",
            feature = "discord",
            feature = "matrix",
            feature = "mattermost",
            feature = "whatsapp"
        )))]
        None
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }
    /// Provider event key, unique within the relevant bot or workspace.
    pub fn event_id(&self) -> &str {
        &self.event_id
    }
    pub fn sender_id(&self) -> &str {
        &self.sender_id
    }
    pub fn conversation_id(&self) -> &str {
        &self.conversation_id
    }
    /// Classify the inbound location without changing its private reply route.
    pub fn context(&self) -> ChatContext<'_> {
        #[cfg(feature = "slack")]
        if let Destination::Slack {
            thread_reply: false,
            ..
        } = self.destination.as_ref()
        {
            return ChatContext::Main;
        }
        #[cfg(feature = "discord")]
        if let Destination::Discord {
            guild: Some(_),
            resolved_main: false,
            parent: None,
            ..
        } = self.destination.as_ref()
        {
            return ChatContext::Unknown;
        }
        self.thread_id()
            .map_or(ChatContext::Main, ChatContext::Thread)
    }

    /// Parent channel, when a connector such as Discord treats a thread as its
    /// own channel. Informational only: it does not grant access to the thread.
    pub fn parent_conversation_id(&self) -> Option<&str> {
        #[cfg(feature = "discord")]
        if let Destination::Discord { parent, .. } = self.destination.as_ref() {
            return parent.as_deref();
        }
        None
    }

    /// Legacy reply anchor. Use [Self::context] to classify incoming messages.
    pub fn thread_id(&self) -> Option<&str> {
        self.thread_id.as_deref()
    }
    pub fn text(&self) -> &str {
        &self.text
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Receipt {
    /// Provider-issued identifier for the sent message.
    pub message_id: String,
}

#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum Error {
    #[error("missing or invalid connector settings")]
    Configuration,
    #[error("message does not belong to this connector")]
    WrongDestination,
    #[error("empty or oversized reply text")]
    TextLimit,
    #[error("file name or size is not supported")]
    AttachmentLimit,
    #[error("invalid provider payload")]
    Payload,
    #[error("request could not be authenticated")]
    Authentication,
    #[error("provider request failed; delivery may be unknown")]
    Transport,
    #[error("provider rejected the request (HTTP {0})")]
    Rejected(u16),
    #[error("Chat gateway connection ended (close code: {0:?})")]
    GatewayClosed(Option<u16>),
    #[error("Chat gateway heartbeat or startup timed out")]
    GatewayTimeout,
    #[error("Chat gateway message queue is full; reconnect explicitly")]
    GatewayBackpressure,
    #[error("provider returned an unsuccessful result")]
    ProviderRejected,
    #[error("this connector does not support the requested chat operation")]
    Unsupported,
    #[error("this chat turn has already ended")]
    TurnClosed,
    #[error("provider rate limited the request")]
    RateLimited { retry_after_seconds: Option<u64> },
}

/// Evidence from one completed text reply, not permission to retry.
/// Keep the original result for the receipt or error details.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ReplyOutcome {
    /// A receipt was returned. This does not establish display or read status.
    Accepted,
    /// The connector refused the reply before sending the message.
    NotSent,
    /// An explicit refusal, including a provider policy check.
    Rejected,
    /// A throttle response. A missing delay does not mean retry immediately.
    RateLimited { retry_after_seconds: Option<u64> },
    /// Delivery cannot be established. Reconcile before another attempt.
    Unknown,
}

impl ReplyOutcome {
    /// Classify a single built-in connector's text reply, not a multi-step job,
    /// attachment upload, gateway event, or whole turn. A cancelled operation
    /// with no result must be treated as unknown by the caller.
    ///
    /// ```
    /// use soulsteads_chat_connector::{Message, Reply, ReplyOutcome};
    /// # async fn example(bot: &impl Reply, message: &Message) {
    /// let result = bot.reply(message, "Received").await;
    /// let outcome = ReplyOutcome::classify(&result);
    /// // Retain `result` with the attempt; never replay an unknown outcome blindly.
    /// # }
    /// ```
    pub fn classify(result: &Result<Receipt, Error>) -> Self {
        match result {
            Ok(_) => Self::Accepted,
            Err(
                Error::WrongDestination
                | Error::Configuration
                | Error::TextLimit
                | Error::Unsupported,
            ) => Self::NotSent,
            Err(Error::RateLimited {
                retry_after_seconds,
            }) => Self::RateLimited {
                retry_after_seconds: *retry_after_seconds,
            },
            Err(Error::Rejected(429)) => Self::RateLimited {
                retry_after_seconds: None,
            },
            // Timeouts, redirects, server failures and malformed success bodies
            // are not evidence that a send had no effect.
            Err(Error::Rejected(408)) => Self::Unknown,
            Err(Error::ProviderRejected | Error::Rejected(400..=499)) => Self::Rejected,
            Err(_) => Self::Unknown,
        }
    }
}

/// Send one plain-text reply to the message's original conversation/thread.
/// No retry on an unknown result, and no automatic truncation.
pub trait Reply {
    fn reply(
        &self,
        to: &Message,
        text: &str,
    ) -> impl Future<Output = Result<Receipt, Error>> + Send;

    /// Deliver a value produced by the built-in formatter. Most applications
    /// should call `Chat::respond` instead and pass the original agent text.
    #[cfg(feature = "formatting")]
    fn reply_formatted(
        &self,
        to: &Message,
        text: &format::FormattedText,
    ) -> impl Future<Output = Result<Receipt, Error>> + Send
    where
        Self: Sync,
    {
        async move {
            if text.provider() != to.provider() {
                return Err(Error::WrongDestination);
            }
            self.reply(to, text.plain()).await
        }
    }

    #[cfg(feature = "formatting")]
    #[doc(hidden)]
    fn reply_formatted_in_context(
        &self,
        to: &Message,
        text: &format::FormattedText,
    ) -> impl Future<Output = Result<Receipt, Error>> + Send
    where
        Self: Sync,
    {
        self.reply_formatted(to, text)
    }

    #[cfg(feature = "formatting")]
    #[doc(hidden)]
    fn supports_edits(&self) -> bool {
        false
    }

    #[cfg(feature = "formatting")]
    #[doc(hidden)]
    fn edit_formatted(
        &self,
        _to: &Message,
        _posted: &PostedReply,
        _text: &format::FormattedText,
    ) -> impl Future<Output = Result<(), Error>> + Send {
        std::future::ready(Err(Error::Unsupported))
    }
}

#[cfg(any(
    feature = "discord",
    feature = "slack",
    feature = "telegram",
    feature = "mattermost",
    feature = "matrix",
    feature = "whatsapp",
    feature = "web"
))]
fn check_text(text: &str, limit: usize) -> Result<(), Error> {
    if text.trim().is_empty() || text.encode_utf16().count() > limit {
        return Err(Error::TextLimit);
    }
    Ok(())
}

/// Whether the provider accepted an ephemeral typing signal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TypingOutcome {
    /// The server accepted the signal; it may not appear in every client.
    Sent,
    /// No native typing signal is available for this connector or destination.
    /// No placeholder message, read receipt, or other substitute was sent.
    Unsupported,
}

/// Signal typing for the original conversation after admitting an event.
/// One call attempts at most one signal. There are no automatic renewals,
/// retries or fallback messages. Treat this as optional; do not block replies
/// on an unsupported or failed typing signal.
pub trait Typing {
    fn typing(&self, to: &Message) -> impl Future<Output = Result<TypingOutcome, Error>> + Send;
}

#[cfg(any(feature = "telegram", feature = "chat-selection"))]
fn bounded_chat_label(value: Option<&str>) -> Option<String> {
    let cleaned: String = value?.chars().take(512).filter(|ch| {
        !ch.is_control() && !matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{206f}')
    }).take(96).collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}
