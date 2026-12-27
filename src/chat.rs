use crate::{
    Error, Message, PostedReply, Receipt, Reply, Typing, TypingOutcome,
    format::{self, ToolKind, ToolPreview, ToolStatus},
};
use std::{future::Future, pin::Pin};

/// In-flight delivery or typing operation started by a [Chat] connector.
pub type ChatOperation<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

/// The same agent-facing operations for any supported connector. An app can
/// keep different configured installations together as `Arc<dyn Chat>`.
/// Always retain the connector that produced the event; never route by an ID
/// or provider name typed into the conversation.
pub trait Chat: Send + Sync {
    /// Translate an agent's Markdown into the reply format for the original
    /// chat. Existing callers can still use [Reply::reply] for plain text.
    fn respond<'a>(&'a self, to: &'a Message, agent_text: &'a str) -> ChatOperation<'a, Receipt>;

    /// Reply to this specific inbound message. Native providers attach
    /// their message reference. Slack and Mattermost keep the thread root
    /// and quote a short literal excerpt of the actual inbound message.
    /// Web hosts render the quote from the delivered reply reference.
    fn respond_quoted<'a>(
        &'a self,
        _to: &'a Message,
        _agent_text: &'a str,
    ) -> ChatOperation<'a, Receipt> {
        Box::pin(std::future::ready(Err(Error::Unsupported)))
    }

    /// Respond on the same surface the message came from. A main-channel
    /// message stays in main chat; a thread reply stays in that exact thread.
    /// Unlike [Self::respond], this does not start a new Slack/Mattermost thread.
    fn respond_in_context<'a>(
        &'a self,
        to: &'a Message,
        agent_text: &'a str,
    ) -> ChatOperation<'a, Receipt> {
        Box::pin(async move {
            if to.context() == crate::ChatContext::Unknown {
                return Err(Error::Unsupported);
            }
            self.respond(to, agent_text).await
        })
    }

    /// Display a tool call in the original main chat or exact thread with a
    /// consistent icon and status. The app can
    /// share a command preview without sharing stdout/stderr. Output appears
    /// only if the caller explicitly includes it in `preview`.
    fn show_tool<'a>(
        &'a self,
        to: &'a Message,
        tool_name: &'a str,
        status: ToolStatus,
        preview: ToolPreview<'a>,
    ) -> ChatOperation<'a, Receipt>;

    /// Send a native typing signal when available. Never posts a substitute
    /// chat message or implicitly marks the inbound message read.
    fn indicate_typing<'a>(&'a self, to: &'a Message) -> ChatOperation<'a, TypingOutcome>;

    #[doc(hidden)]
    fn supports_tool_edits(&self) -> bool {
        false
    }

    #[doc(hidden)]
    fn post_tool_page<'a>(
        &'a self,
        _to: &'a Message,
        _text: &'a format::FormattedText,
    ) -> ChatOperation<'a, PostedReply> {
        Box::pin(std::future::ready(Err(Error::Unsupported)))
    }

    #[doc(hidden)]
    fn replace_tool_page<'a>(
        &'a self,
        _to: &'a Message,
        _posted: &'a PostedReply,
        _text: &'a format::FormattedText,
    ) -> ChatOperation<'a, ()> {
        Box::pin(std::future::ready(Err(Error::Unsupported)))
    }
}

impl<T: Reply + Typing + Send + Sync> Chat for T {
    fn respond<'a>(&'a self, to: &'a Message, agent_text: &'a str) -> ChatOperation<'a, Receipt> {
        Box::pin(async move {
            let text = format::render(to.provider(), agent_text);
            self.reply_formatted(to, &text).await
        })
    }

    fn respond_quoted<'a>(
        &'a self,
        to: &'a Message,
        agent_text: &'a str,
    ) -> ChatOperation<'a, Receipt> {
        Box::pin(async move {
            let text = format::render_quoted(to, agent_text)?;
            self.reply_formatted(to, &text).await
        })
    }

    fn respond_in_context<'a>(
        &'a self,
        to: &'a Message,
        agent_text: &'a str,
    ) -> ChatOperation<'a, Receipt> {
        Box::pin(async move {
            if to.context() == crate::ChatContext::Unknown {
                return Err(Error::Unsupported);
            }
            let text = format::render(to.provider(), agent_text);
            self.reply_formatted_in_context(to, &text).await
        })
    }

    fn show_tool<'a>(
        &'a self,
        to: &'a Message,
        tool_name: &'a str,
        status: ToolStatus,
        preview: ToolPreview<'a>,
    ) -> ChatOperation<'a, Receipt> {
        Box::pin(async move {
            if to.context() == crate::ChatContext::Unknown {
                return Err(Error::Unsupported);
            }
            let text = format::tool_notice(
                to.provider(),
                ToolKind::from_name(tool_name),
                status,
                preview,
            );
            self.reply_formatted_in_context(to, &text).await
        })
    }

    fn indicate_typing<'a>(&'a self, to: &'a Message) -> ChatOperation<'a, TypingOutcome> {
        Box::pin(self.typing(to))
    }

    fn supports_tool_edits(&self) -> bool {
        self.supports_edits()
    }

    fn post_tool_page<'a>(
        &'a self,
        to: &'a Message,
        text: &'a format::FormattedText,
    ) -> ChatOperation<'a, PostedReply> {
        Box::pin(async move {
            if to.context() == crate::ChatContext::Unknown {
                return Err(Error::Unsupported);
            }
            self.reply_formatted_in_context(to, text)
                .await
                .map(|receipt| PostedReply::new(to, receipt))
        })
    }

    fn replace_tool_page<'a>(
        &'a self,
        to: &'a Message,
        posted: &'a PostedReply,
        text: &'a format::FormattedText,
    ) -> ChatOperation<'a, ()> {
        Box::pin(self.edit_formatted(to, posted, text))
    }
}
