//! Independent chat transports. The caller decides who is allowed to invoke its
//! app, persists deduplication state, and handles credentials.
#![forbid(unsafe_code)]
use std::future::Future;

#[cfg(feature = "discord")]
pub mod discord;
#[cfg(any(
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
        feature = "whatsapp"
    )
))]
mod test_support;
#[cfg(feature = "whatsapp")]
pub mod whatsapp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Provider {
    Telegram,
    Slack,
    Discord,
    Mattermost,
    Matrix,
    WhatsApp,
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
        feature = "whatsapp"
    ))]
    destination: Box<Destination>,
}

#[cfg(any(
    feature = "discord",
    feature = "slack",
    feature = "telegram",
    feature = "mattermost",
    feature = "matrix",
    feature = "whatsapp"
))]
#[derive(Clone, Debug)]
enum Destination {
    #[cfg(feature = "mattermost")]
    Mattermost {
        origin: String,
        bot: String,
        channel: String,
        root: String,
    },
    #[cfg(feature = "matrix")]
    Matrix {
        connector: std::sync::Arc<()>,
        room: String,
        event: String,
        thread: Option<String>,
    },
    #[cfg(feature = "whatsapp")]
    WhatsApp {
        account: String,
        phone: String,
        contact: String,
        message: String,
    },
    #[cfg(feature = "discord")]
    Discord {
        bot: String,
        channel: String,
        message: String,
    },
    #[cfg(feature = "telegram")]
    Telegram {
        bot: String,
        chat: i64,
        message: i64,
        topic: Option<i64>,
    },
    #[cfg(feature = "slack")]
    Slack {
        team: String,
        app: String,
        channel: String,
        root: String,
    },
}

impl Message {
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
    #[error("provider rate limited the request")]
    RateLimited { retry_after_seconds: Option<u64> },
}

/// Send one plain-text reply to the message's original conversation/thread.
/// No retry on an unknown result, and no automatic truncation.
pub trait Reply {
    fn reply(
        &self,
        to: &Message,
        text: &str,
    ) -> impl Future<Output = Result<Receipt, Error>> + Send;
}

#[cfg(any(
    feature = "discord",
    feature = "slack",
    feature = "telegram",
    feature = "mattermost",
    feature = "matrix",
    feature = "whatsapp"
))]
fn check_text(text: &str, limit: usize) -> Result<(), Error> {
    if text.trim().is_empty() || text.encode_utf16().count() > limit {
        return Err(Error::TextLimit);
    }
    Ok(())
}
