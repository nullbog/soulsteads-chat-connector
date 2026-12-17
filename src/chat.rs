use crate::{
    Error, Message, Receipt, Reply, Typing, TypingOutcome,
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

    /// Display a tool call with a consistent icon and status. The app can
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
}

impl<T: Reply + Typing + Send + Sync> Chat for T {
    fn respond<'a>(&'a self, to: &'a Message, agent_text: &'a str) -> ChatOperation<'a, Receipt> {
        Box::pin(async move {
            let text = format::render(to.provider(), agent_text);
            self.reply_formatted(to, &text).await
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
            let text = format::tool_notice(
                to.provider(),
                ToolKind::from_name(tool_name),
                status,
                preview,
            );
            self.reply_formatted(to, &text).await
        })
    }

    fn indicate_typing<'a>(&'a self, to: &'a Message) -> ChatOperation<'a, TypingOutcome> {
        Box::pin(self.typing(to))
    }
}
