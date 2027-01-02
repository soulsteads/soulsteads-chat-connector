//! Optional in-memory browser chat transport. The hosting application owns
//! authentication, session routing, and any durable history or job state.

use crate::format::{FormattedText, Syntax};
mod approvals;
mod menus;
use crate::{
    Attachment, AttachmentChat, AttachmentFuture, AttachmentInfo, Destination, Error, Message,
    PostedReply, Provider, Receipt, Reply, Typing, TypingOutcome, check_text,
};
pub use approvals::{WebApprovalChoice, WebPendingApproval};
pub use menus::{WebMenuChoice, WebMenuStyle, WebPendingMenu};
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

const INPUT_LIMIT: usize = 4096;
const OUTPUT_LIMIT: usize = 8192;
const HTML_LIMIT: usize = 48 * 1024;
const RETAINED: usize = 64;
const RETAINED_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;
const INBOX_LIMIT: usize = 32;
const TYPING_DURATION: Duration = Duration::from_secs(5);
const MAX_BROWSER_ID: u64 = (1 << 53) - 1;

#[derive(Clone)]
pub struct WebChat {
    inner: Arc<Inner>,
}

struct Inner {
    conversation_id: String,
    thread_id: Option<String>,
    binding: Arc<()>,
    inbound: mpsc::Sender<Message>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    sequence: u64,
    transcript: VecDeque<Row>,
    evicted_through: u64,
    attachment_bytes: usize,
}

struct Row {
    changed_at: u64,
    typing_until: Option<Instant>,
    value: WebMessage,
    attachment: Option<Attachment>,
}

impl State {
    fn typing_for(&mut self, event_id: &str) -> Option<&mut Option<Instant>> {
        let id = event_id.parse::<u64>().ok()?;
        self.transcript
            .iter_mut()
            .find(|row| row.value.id == id && row.value.role == Role::User)
            .map(|row| &mut row.typing_until)
    }

    fn next(&self) -> Result<u64, Error> {
        self.sequence
            .checked_add(1)
            .filter(|value| *value <= MAX_BROWSER_ID)
            .ok_or(Error::Transport)
    }

    fn append(&mut self, message: WebMessage, attachment: Option<Attachment>) {
        self.sequence = message.id;
        let new_bytes = attachment.as_ref().map_or(0, |value| value.bytes().len());
        while self.transcript.len() >= RETAINED
            || self.attachment_bytes + new_bytes > RETAINED_ATTACHMENT_BYTES
        {
            let Some(evicted) = self.transcript.pop_front() else {
                break;
            };
            self.attachment_bytes -= evicted
                .attachment
                .as_ref()
                .map_or(0, |file| file.bytes().len());
            self.evicted_through = self.evicted_through.max(message.id);
        }
        self.attachment_bytes += new_bytes;
        self.transcript.push_back(Row {
            changed_at: message.id,
            typing_until: None,
            value: message,
            attachment,
        });
    }
}

/// Body and optional safe formatted projection for one transcript row.
#[derive(Clone, Debug, Serialize)]
pub struct WebMessage {
    pub id: u64,
    pub role: Role,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formatted_html: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    /// Render a quoted preview of the referenced message when it is available.
    pub quote_source: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment: Option<AttachmentInfo>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

/// Snapshot of retained new rows and the transient typing indicator.
#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub cursor: u64,
    /// Some rows have been evicted, or the cursor belongs to a prior session.
    pub gap: bool,
    pub typing: bool,
    pub messages: Vec<WebMessage>,
}

impl WebChat {
    /// Create a provider for the main timeline of an app-owned conversation.
    /// The receiver is bounded; consume it continuously and handle backpressure
    /// at ingress. The conversation ID does not authorize a reply or join.
    pub fn new(
        conversation_id: impl Into<String>,
    ) -> Result<(Self, mpsc::Receiver<Message>), Error> {
        Self::create(conversation_id.into(), None)
    }

    /// Create a provider for a thread selected by the host. The provider state,
    /// queue, and cursors are separate from the room's main timeline and from
    /// other threads. Even identical IDs on separately created instances do
    /// not make their message or reply handles interchangeable.
    pub fn for_thread(
        conversation_id: impl Into<String>,
        thread_id: impl Into<String>,
    ) -> Result<(Self, mpsc::Receiver<Message>), Error> {
        Self::create(conversation_id.into(), Some(thread_id.into()))
    }

    fn create(
        conversation_id: String,
        thread_id: Option<String>,
    ) -> Result<(Self, mpsc::Receiver<Message>), Error> {
        if !valid_identifier(&conversation_id)
            || thread_id.as_deref().is_some_and(|id| !valid_identifier(id))
        {
            return Err(Error::Configuration);
        }
        let (inbound, receiver) = mpsc::channel(INBOX_LIMIT);
        Ok((
            Self {
                inner: Arc::new(Inner {
                    conversation_id,
                    thread_id,
                    binding: Arc::new(()),
                    inbound,
                    state: Mutex::default(),
                }),
            },
            receiver,
        ))
    }

    /// Submit only after the host selects this conversation and independently
    /// authenticates and admits the sender. Never use a browser field to decide
    /// who a user is or which instance they can read.
    pub fn submit(&self, sender_id: &str, text: &str) -> Result<String, Error> {
        self.submit_inner(sender_id, text, None)
    }

    /// Submit a single file, with an optional text caption. Apply the same
    /// authentication and admission checks as for [Self::submit].
    pub fn submit_with_attachment(
        &self,
        sender_id: &str,
        text: &str,
        attachment: Attachment,
    ) -> Result<String, Error> {
        self.submit_inner(sender_id, text, Some(attachment))
    }

    fn submit_inner(
        &self,
        sender_id: &str,
        text: &str,
        attachment: Option<Attachment>,
    ) -> Result<String, Error> {
        if !valid_identifier(sender_id) {
            return Err(Error::Authentication);
        }
        if attachment.is_none() || !text.trim().is_empty() {
            check_text(text, INPUT_LIMIT)?;
        } else if text.encode_utf16().count() > INPUT_LIMIT {
            return Err(Error::TextLimit);
        }
        let mut state = self.state()?;
        let id = state.next()?;
        let event_id = id.to_string();
        let text = text.to_owned();
        let incoming = Message {
            provider: Provider::Web,
            event_id: event_id.clone(),
            sender_id: sender_id.into(),
            conversation_id: self.inner.conversation_id.clone(),
            thread_id: self.inner.thread_id.clone(),
            text: text.clone(),
            destination: Box::new(Destination::Web {
                session: self.inner.binding.clone(),
                attachment: attachment.clone(),
            }),
        };
        self.inner
            .inbound
            .try_send(incoming)
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => Error::GatewayBackpressure,
                mpsc::error::TrySendError::Closed(_) => Error::Transport,
            })?;
        // Keep the user row before any corresponding outbound reply, even if
        // the receiving task acquires its event immediately.
        state.append(
            WebMessage {
                id,
                role: Role::User,
                text,
                formatted_html: None,
                in_reply_to: None,
                quote_source: false,
                attachment: attachment.as_ref().map(Attachment::info),
            },
            attachment,
        );
        Ok(event_id)
    }

    /// Read retained rows after a transcript cursor. The caller must already
    /// authorize access. Start with cursor zero and treat a gap as omitted data.
    pub fn snapshot_after(&self, after: u64) -> Result<Snapshot, Error> {
        let state = self.state()?;
        let now = Instant::now();
        let reset = after > state.sequence;
        let gap = reset || after < state.evicted_through;
        let messages = state
            .transcript
            .iter()
            .filter(|row| gap || row.changed_at > after)
            .map(|row| row.value.clone())
            .collect();
        Ok(Snapshot {
            cursor: state.sequence,
            gap,
            typing: state
                .transcript
                .iter()
                .any(|row| row.typing_until.is_some_and(|expiry| expiry > now)),
            messages,
        })
    }

    /// Clear the typing indicator for this inbound event on cancellation or error.
    /// This is idempotent and leaves concurrent turns untouched.
    pub fn stop_typing(&self, to: &Message) -> Result<(), Error> {
        self.require_origin(to)?;
        if let Some(typing) = self.state()?.typing_for(to.event_id()) {
            *typing = None;
        }
        Ok(())
    }

    /// Read a retained file in this instance after the host has authorized
    /// this reader for the conversation. A row ID is not an access token.
    pub fn retained_attachment(&self, row_id: u64) -> Result<Option<Attachment>, Error> {
        Ok(self
            .state()?
            .transcript
            .iter()
            .find(|row| row.value.id == row_id)
            .and_then(|row| row.attachment.clone()))
    }

    fn state(&self) -> Result<MutexGuard<'_, State>, Error> {
        self.inner.state.lock().map_err(|_| Error::Transport)
    }

    fn require_origin(&self, event: &Message) -> Result<(), Error> {
        if matches!(
            event.destination.as_ref(),
            Destination::Web { session, .. } if Arc::ptr_eq(session, &self.inner.binding)
        ) {
            Ok(())
        } else {
            Err(Error::WrongDestination)
        }
    }

    fn deliver(
        &self,
        to: &Message,
        plain: &str,
        formatted_html: Option<&str>,
        quote_source: bool,
        attachment: Option<Attachment>,
    ) -> Result<Receipt, Error> {
        self.require_origin(to)?;
        if attachment.is_none() || !plain.trim().is_empty() {
            check_text(plain, OUTPUT_LIMIT)?;
        } else if plain.encode_utf16().count() > OUTPUT_LIMIT {
            return Err(Error::TextLimit);
        }
        if let Some(html) = formatted_html {
            check_text(html, HTML_LIMIT)?;
        }
        let mut state = self.state()?;
        let id = state.next()?;
        state.append(
            WebMessage {
                id,
                role: Role::Assistant,
                text: plain.to_owned(),
                formatted_html: formatted_html.map(str::to_owned),
                in_reply_to: Some(to.event_id().to_owned()),
                quote_source,
                attachment: attachment.as_ref().map(Attachment::info),
            },
            attachment,
        );
        if let Some(typing) = state.typing_for(to.event_id()) {
            *typing = None;
        }
        Ok(Receipt {
            message_id: id.to_string(),
        })
    }
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

impl Reply for WebChat {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        self.deliver(to, text, None, false, None)
    }

    async fn reply_formatted(&self, to: &Message, text: &FormattedText) -> Result<Receipt, Error> {
        if text.provider() != Provider::Web {
            return Err(Error::WrongDestination);
        }
        // The common renderer supplies the same conservative HTML subset as
        // Matrix; callers cannot construct arbitrary FormattedText values.
        let html = (text.syntax() == Syntax::MatrixHtml).then(|| text.body());
        self.deliver(to, text.plain(), html, text.quote_source, None)
    }

    fn supports_edits(&self) -> bool {
        true
    }

    async fn edit_formatted(
        &self,
        to: &Message,
        posted: &PostedReply,
        text: &FormattedText,
    ) -> Result<(), Error> {
        self.require_origin(to)?;
        posted.validate(to)?;
        if text.provider() != Provider::Web {
            return Err(Error::WrongDestination);
        }
        check_text(text.plain(), OUTPUT_LIMIT)?;
        let html = (text.syntax() == Syntax::MatrixHtml).then(|| text.body());
        if let Some(html) = html {
            check_text(html, HTML_LIMIT)?;
        }
        let message_id = posted
            .message_id()
            .parse::<u64>()
            .map_err(|_| Error::WrongDestination)?;
        let mut state = self.state()?;
        let sequence = state.next()?;
        let row = state
            .transcript
            .iter_mut()
            .find(|row| {
                row.value.id == message_id
                    && row.value.role == Role::Assistant
                    && row.value.in_reply_to.as_deref() == Some(to.event_id())
            })
            .ok_or(Error::WrongDestination)?;
        row.value.text = text.plain().to_owned();
        row.value.formatted_html = html.map(str::to_owned);
        row.changed_at = sequence;
        state.sequence = sequence;
        Ok(())
    }
}

impl AttachmentChat for WebChat {
    fn receive_attachment<'a>(
        &'a self,
        message: &'a Message,
    ) -> AttachmentFuture<'a, Option<Attachment>> {
        Box::pin(async move {
            self.require_origin(message)?;
            match message.destination.as_ref() {
                Destination::Web { attachment, .. } => Ok(attachment.clone()),
                #[allow(unreachable_patterns)]
                _ => Err(Error::WrongDestination),
            }
        })
    }

    fn reply_with_attachment<'a>(
        &'a self,
        to: &'a Message,
        text: &'a str,
        attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(async move { self.deliver(to, text, None, false, Some(attachment.clone())) })
    }
}

impl Typing for WebChat {
    async fn typing(&self, to: &Message) -> Result<TypingOutcome, Error> {
        self.require_origin(to)?;
        let mut state = self.state()?;
        let Some(typing) = state.typing_for(to.event_id()) else {
            return Ok(TypingOutcome::Unsupported);
        };
        *typing = Some(Instant::now() + TYPING_DURATION);
        Ok(TypingOutcome::Sent)
    }
}

#[cfg(test)]
#[path = "../tests/unit/web.rs"]
mod tests;
