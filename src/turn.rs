//! Presentation state for one admitted turn. Provider IDs and receipts stay
//! behind the chat interface; the host retains agent and approval policy.

#[cfg(feature = "acp")]
mod acp;
use crate::{
    Chat, Error, Message, Receipt, TypingOutcome,
    format::{self, FormattedText, ToolKind, ToolPreview, ToolStatus},
};
#[cfg(feature = "acp")]
pub use acp::AcpToolPreview;

const ROWS_PER_PAGE: usize = 4;
const MAX_CALLS: usize = 64;
const MAX_BUFFERED_REPLY: usize = 8192;

/// A provider reply that this crate posted, bound to the incoming event.
/// The provider message ID is available for logs and reconciliation, but a
/// caller cannot fabricate a handle by passing a raw message ID.
pub struct PostedReply {
    origin: Message,
    receipt: Receipt,
}

impl PostedReply {
    pub(crate) fn new(to: &Message, receipt: Receipt) -> Self {
        let mut origin = to.clone();
        origin.text.clear();
        Self { origin, receipt }
    }

    pub fn message_id(&self) -> &str {
        &self.receipt.message_id
    }

    pub(crate) fn validate(&self, to: &Message) -> Result<(), Error> {
        if self.origin.provider() == to.provider()
            && self.origin.event_id() == to.event_id()
            && self.origin.conversation_id() == to.conversation_id()
            && self.origin.thread_id() == to.thread_id()
            && self.origin.sender_id() == to.sender_id()
            && same_installation(&self.origin, to)
        {
            Ok(())
        } else {
            Err(Error::WrongDestination)
        }
    }
}

// Public message metadata is not an installation identity (e.g. two Slack
// workspaces can use the same event ID). Compare the private route as well.
#[cfg(any(
    feature = "telegram",
    feature = "slack",
    feature = "discord",
    feature = "mattermost",
    feature = "matrix",
    feature = "web",
))]
fn same_installation(a: &Message, b: &Message) -> bool {
    use crate::Destination::*;
    #[allow(unreachable_patterns)]
    match (a.destination.as_ref(), b.destination.as_ref()) {
        #[cfg(feature = "telegram")]
        (Telegram { bot: a, .. }, Telegram { bot: b, .. }) => a == b,
        #[cfg(feature = "slack")]
        (
            Slack {
                team: a, app: x, ..
            },
            Slack {
                team: b, app: y, ..
            },
        ) => a == b && x == y,
        #[cfg(feature = "discord")]
        (Discord { bot: a, .. }, Discord { bot: b, .. }) => a == b,
        #[cfg(feature = "mattermost")]
        (
            Mattermost {
                origin: a, bot: x, ..
            },
            Mattermost {
                origin: b, bot: y, ..
            },
        ) => a == b && x == y,
        #[cfg(feature = "matrix")]
        (Matrix { connector: a, .. }, Matrix { connector: b, .. }) => std::sync::Arc::ptr_eq(a, b),
        #[cfg(feature = "web")]
        (Web { session: a, .. }, Web { session: b, .. }) => std::sync::Arc::ptr_eq(a, b),
        _ => false,
    }
}

#[cfg(not(any(
    feature = "telegram",
    feature = "slack",
    feature = "discord",
    feature = "mattermost",
    feature = "matrix",
    feature = "web",
)))]
fn same_installation(_a: &Message, _b: &Message) -> bool {
    false
}

/// Which caller-approved fields should be displayed for this turn.
/// Command previews are on by default; arbitrary tool arguments and output
/// are off. This is not a secret filter. Approve or redact previews upstream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ToolDisplay {
    pub commands: bool,
    pub inputs: bool,
    pub outputs: bool,
}

impl Default for ToolDisplay {
    fn default() -> Self {
        Self {
            commands: true,
            inputs: false,
            outputs: false,
        }
    }
}

/// An agent tool update, independent of the chat and agent protocols.
/// Commands, other input, and output are separate; nothing is inferred from
/// a display label or from stdout.
pub struct ToolUpdate<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub status: ToolStatus,
    /// Stable grouping key, if the agent adapter reports repeated calls as a
    /// group. A new ID increments the group count; another update does not.
    pub repeat_group: Option<&'a str>,
    pub command: Option<&'a str>,
    pub input: Option<&'a str>,
    pub output: Option<&'a str>,
    pub exit_code: Option<i32>,
}

impl<'a> ToolUpdate<'a> {
    pub fn new(id: &'a str, name: &'a str, status: ToolStatus) -> Self {
        Self {
            id,
            name,
            status,
            repeat_group: None,
            command: None,
            input: None,
            output: None,
            exit_code: None,
        }
    }
}

/// Events from an app's active agent turn. Final and interrupted settle
/// unfinished tool calls without inventing a success.
#[non_exhaustive]
pub enum AgentEvent<'a> {
    Typing,
    Tool(ToolUpdate<'a>),
    /// Buffer agent output. Web chat updates one provisional reply in place;
    /// the other connectors wait for the final reply.
    TextDelta(&'a str),
    Final(&'a str),
    Interrupted,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum TurnDelivery {
    Typing(TypingOutcome),
    /// An unchanged, pending-on-no-edit, or fully delivered update.
    Activity,
    TextBuffered,
    Finished {
        reply: Option<Receipt>,
        /// A failed activity post does not prevent a final reply.
        activity_error: Option<Error>,
    },
}

struct Call {
    id: String,
    row: usize,
    kind: ToolKind,
    status: ToolStatus,
    command: Option<String>,
    input: Option<String>,
    output: Option<String>,
}

#[derive(Default)]
struct Page {
    state: DeliveryState,
    last: Option<FormattedText>,
}

#[derive(Default)]
enum DeliveryState {
    #[default]
    New,
    Confirmed(PostedReply),
    /// A cancellation or failed operation might have reached the provider.
    /// Never substitute a fresh post or replay the write.
    Uncertain,
}

/// One presentation stream for a single incoming message. The app should
/// retain and feed this value while the agent runs; the crate takes care of
/// chat formatting, batching, original routing and provider-side edits.
pub struct Turn<'a> {
    chat: &'a dyn Chat,
    origin: &'a Message,
    display: ToolDisplay,
    rows: Vec<Option<String>>,
    calls: Vec<Call>,
    pages: Vec<Page>,
    output: String,
    output_units: usize,
    #[cfg(feature = "web")]
    stream: Page,
    finished: bool,
}

impl<'a> Turn<'a> {
    pub fn new(chat: &'a dyn Chat, origin: &'a Message, display: ToolDisplay) -> Self {
        Self {
            chat,
            origin,
            display,
            rows: Vec::new(),
            calls: Vec::new(),
            pages: Vec::new(),
            output: String::new(),
            output_units: 0,
            #[cfg(feature = "web")]
            stream: Page::default(),
            finished: false,
        }
    }

    pub async fn handle(&mut self, event: AgentEvent<'_>) -> Result<TurnDelivery, Error> {
        if self.finished {
            return Err(Error::TurnClosed);
        }
        match event {
            AgentEvent::Typing => self
                .chat
                .indicate_typing(self.origin)
                .await
                .map(TurnDelivery::Typing),
            AgentEvent::Tool(update) => {
                if let Some(page) = self.apply(update)?
                    && self.chat.supports_tool_edits()
                {
                    self.publish(page).await?;
                }
                Ok(TurnDelivery::Activity)
            }
            AgentEvent::TextDelta(chunk) => {
                let available = MAX_BUFFERED_REPLY - self.output_units;
                let units = chunk.encode_utf16().take(available + 1).count();
                if units > available {
                    return Err(Error::TextLimit);
                }
                self.output_units += units;
                self.output.push_str(chunk);
                #[cfg(feature = "web")]
                if self.origin.provider() == crate::Provider::Web && !self.output.trim().is_empty()
                {
                    deliver_page(
                        self.chat,
                        self.origin,
                        &mut self.stream,
                        format::render(crate::Provider::Web, &self.output),
                    )
                    .await?;
                }
                Ok(TurnDelivery::TextBuffered)
            }
            AgentEvent::Final(text) => self.finish(Some(text)).await,
            AgentEvent::Interrupted => self.finish(None).await,
        }
    }

    fn apply(&mut self, update: ToolUpdate<'_>) -> Result<Option<usize>, Error> {
        self.apply_with_kind(update, None)
    }

    fn apply_with_kind(
        &mut self,
        update: ToolUpdate<'_>,
        explicit_kind: Option<ToolKind>,
    ) -> Result<Option<usize>, Error> {
        let valid_id =
            |s: &str| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control);
        if !valid_id(update.id) || update.repeat_group.is_some_and(|id| !valid_id(id)) {
            return Err(Error::Payload);
        }
        let i = match self.calls.iter().position(|call| call.id == update.id) {
            Some(i) => i,
            None if self.calls.len() >= MAX_CALLS => return Ok(None),
            None => {
                let grouped = update.repeat_group.and_then(|group| {
                    self.rows
                        .iter()
                        .position(|row| row.as_deref() == Some(group))
                });
                let row = grouped.unwrap_or_else(|| {
                    self.rows.push(update.repeat_group.map(str::to_owned));
                    self.rows.len() - 1
                });
                self.calls.push(Call {
                    id: update.id.into(),
                    row,
                    kind: explicit_kind.unwrap_or_else(|| ToolKind::from_name(update.name)),
                    status: ToolStatus::Pending,
                    command: None,
                    input: None,
                    output: None,
                });
                self.calls.len() - 1
            }
        };
        let call = &mut self.calls[i];
        if let Some(kind) = explicit_kind {
            if kind != ToolKind::Terminal {
                call.command = None;
            }
            call.kind = kind;
        }
        let status = if call.kind == ToolKind::Terminal
            && update.status == ToolStatus::Completed
            && update.exit_code.is_some_and(|code| code != 0)
        {
            ToolStatus::Failed
        } else {
            update.status
        };
        if !settled(call.status)
            && (call.status != ToolStatus::Running || status != ToolStatus::Pending)
        {
            call.status = status;
        }
        if self.display.commands
            && call.kind == ToolKind::Terminal
            && let Some(value) = update.command
        {
            let line = value
                .split(['\n', '\r', '\u{0085}', '\u{2028}', '\u{2029}'])
                .next()
                .unwrap_or_default();
            call.command = if format::preview_has_hidden_controls(line) {
                None
            } else {
                bounded(line, 144, line.len() != value.len())
            };
        }
        if self.display.inputs
            && let Some(value) = update.input
        {
            call.input = bounded(value, 96, false);
        }
        if self.display.outputs
            && let Some(value) = update.output
        {
            call.output = bounded(value, 144, false);
        }
        let page = call.row / ROWS_PER_PAGE;
        if self.pages.len() == page {
            self.pages.push(Page::default());
        }
        Ok(Some(page))
    }

    fn render_page(&self, page: usize, previews: bool) -> FormattedText {
        let render_row = |row| {
            let calls = self
                .calls
                .iter()
                .filter(|call| call.row == row)
                .collect::<Vec<_>>();
            let latest = calls[calls.len() - 1];
            let status = if calls.iter().any(|call| !settled(call.status)) {
                ToolStatus::Running
            } else if calls.iter().any(|call| call.status == ToolStatus::Failed) {
                ToolStatus::Failed
            } else if calls
                .iter()
                .any(|call| call.status == ToolStatus::Incomplete)
            {
                ToolStatus::Incomplete
            } else if calls
                .iter()
                .any(|call| call.status == ToolStatus::Cancelled)
            {
                ToolStatus::Cancelled
            } else {
                latest.status
            };
            let status = if calls.len() == 1 {
                latest.status
            } else {
                status
            };
            let summary = previews
                .then(|| {
                    latest
                        .input
                        .as_deref()
                        .map(|input| format!("Input: {input}"))
                })
                .flatten();
            format::tool_notice_count(
                self.origin.provider(),
                latest.kind,
                status,
                ToolPreview {
                    summary: summary.as_deref(),
                    command: previews.then_some(latest.command.as_deref()).flatten(),
                    output: previews.then_some(latest.output.as_deref()).flatten(),
                },
                calls.len(),
            )
        };
        let parts = (page * ROWS_PER_PAGE..((page + 1) * ROWS_PER_PAGE).min(self.rows.len()))
            .map(render_row)
            .collect::<Vec<_>>();
        format::join_notices(self.origin.provider(), &parts)
    }

    async fn publish(&mut self, index: usize) -> Result<(), Error> {
        let mut body = self.render_page(index, true);
        // Respect the smallest of the connector limits even after escaping.
        // A label-only page is preferable to a damaged fence or silent loss.
        if body.body().encode_utf16().take(2001).count() > 2000 {
            body = self.render_page(index, false);
        }
        deliver_page(self.chat, self.origin, &mut self.pages[index], body).await?;
        Ok(())
    }

    async fn finish(&mut self, reply: Option<&str>) -> Result<TurnDelivery, Error> {
        // Mark before awaits: a caller must not replay a possibly sent final.
        self.finished = true;
        for call in &mut self.calls {
            if !settled(call.status) {
                call.status = ToolStatus::Incomplete;
            }
        }
        let mut first_error = None;
        for i in 0..self.pages.len() {
            if let Err(error) = self.publish(i).await {
                first_error.get_or_insert(error);
            }
        }
        let output = std::mem::take(&mut self.output);
        let reply = match reply {
            Some(text) => {
                let text = if text.trim().is_empty() {
                    output.as_str()
                } else {
                    text
                };
                #[cfg(feature = "web")]
                if self.origin.provider() == crate::Provider::Web
                    && !matches!(self.stream.state, DeliveryState::New)
                {
                    let formatted = format::render(crate::Provider::Web, text);
                    let receipt = deliver_page(self.chat, self.origin, &mut self.stream, formatted)
                        .await?
                        .ok_or(Error::Transport)?;
                    return Ok(TurnDelivery::Finished {
                        reply: Some(receipt),
                        activity_error: first_error,
                    });
                }
                Some(self.chat.respond_in_context(self.origin, text).await?)
            }
            None => {
                #[cfg(feature = "web")]
                if self.origin.provider() == crate::Provider::Web
                    && matches!(self.stream.state, DeliveryState::Confirmed(_))
                {
                    let partial = format!("{}\n\n*Interrupted*", output.trim_end());
                    let formatted = format::render(crate::Provider::Web, &partial);
                    if let Err(error) =
                        deliver_page(self.chat, self.origin, &mut self.stream, formatted).await
                    {
                        first_error.get_or_insert(error);
                    }
                }
                None
            }
        };
        Ok(TurnDelivery::Finished {
            reply,
            activity_error: first_error,
        })
    }
}

async fn deliver_page(
    chat: &dyn Chat,
    origin: &Message,
    page: &mut Page,
    body: FormattedText,
) -> Result<Option<Receipt>, Error> {
    if matches!(page.state, DeliveryState::Uncertain) {
        return Ok(None);
    }
    if page.last.as_ref() == Some(&body)
        && let DeliveryState::Confirmed(posted) = &page.state
    {
        return Ok(Some(posted.receipt.clone()));
    }
    let before = std::mem::replace(&mut page.state, DeliveryState::Uncertain);
    let posted = match before {
        DeliveryState::New => chat.post_tool_page(origin, &body).await?,
        DeliveryState::Confirmed(posted) => {
            chat.replace_tool_page(origin, &posted, &body).await?;
            posted
        }
        DeliveryState::Uncertain => return Ok(None),
    };
    let receipt = posted.receipt.clone();
    page.state = DeliveryState::Confirmed(posted);
    page.last = Some(body);
    Ok(Some(receipt))
}

fn settled(status: ToolStatus) -> bool {
    matches!(
        status,
        ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Cancelled | ToolStatus::Incomplete
    )
}

fn bounded(text: &str, max: usize, multiline: bool) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut units = 0;
    let mut cut = text.len();
    for (i, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            cut = i;
            break;
        }
    }
    Some(if multiline || cut < text.len() {
        format!("{}…", &text[..cut])
    } else {
        text.to_owned()
    })
}

#[cfg(all(test, feature = "telegram"))]
#[path = "../tests/unit/turn.rs"]
mod tests;
