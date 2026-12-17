//! Optional in-memory browser chat transport. The hosting application owns
//! authentication, session routing, and any durable history or job state.
mod loopback;

use crate::format::{FormattedText, Syntax};
use crate::{
    Destination, Error, Message, PostedReply, Provider, Receipt, Reply, Typing, TypingOutcome,
    check_text,
};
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
const INBOX_LIMIT: usize = 32;
const TYPING_DURATION: Duration = Duration::from_secs(5);
const MAX_BROWSER_ID: u64 = (1 << 53) - 1;

#[derive(Clone)]
pub struct WebChat {
    inner: Arc<Inner>,
}

struct Inner {
    conversation_id: String,
    binding: Arc<()>,
    inbound: mpsc::Sender<Message>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    sequence: u64,
    transcript: VecDeque<Row>,
    evicted_through: u64,
    typing_until: Option<Instant>,
}

struct Row {
    changed_at: u64,
    value: WebMessage,
}

impl State {
    fn next(&self) -> Result<u64, Error> {
        self.sequence
            .checked_add(1)
            .filter(|value| *value <= MAX_BROWSER_ID)
            .ok_or(Error::Transport)
    }

    fn append(&mut self, message: WebMessage) {
        self.sequence = message.id;
        if self.transcript.len() == RETAINED
            && let Some(evicted) = self.transcript.pop_front()
        {
            self.evicted_through = self.evicted_through.max(evicted.changed_at);
        }
        self.transcript.push_back(Row {
            changed_at: message.id,
            value: message,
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
    /// Create one app-owned conversation. The receiver is bounded; applications
    /// should consume it continuously and handle backpressure at their ingress.
    /// The ID is for app bookkeeping; it does not authorize a reply or join.
    pub fn new(
        conversation_id: impl Into<String>,
    ) -> Result<(Self, mpsc::Receiver<Message>), Error> {
        let conversation_id = conversation_id.into();
        if !valid_identifier(&conversation_id) {
            return Err(Error::Configuration);
        }
        let (inbound, receiver) = mpsc::channel(INBOX_LIMIT);
        Ok((
            Self {
                inner: Arc::new(Inner {
                    conversation_id,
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
        if !valid_identifier(sender_id) {
            return Err(Error::Authentication);
        }
        check_text(text, INPUT_LIMIT)?;
        let mut state = self.state()?;
        let id = state.next()?;
        let event_id = id.to_string();
        let text = text.to_owned();
        let incoming = Message {
            provider: Provider::Web,
            event_id: event_id.clone(),
            sender_id: sender_id.into(),
            conversation_id: self.inner.conversation_id.clone(),
            thread_id: None,
            text: text.clone(),
            destination: Box::new(Destination::Web {
                session: self.inner.binding.clone(),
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
        state.append(WebMessage {
            id,
            role: Role::User,
            text,
            formatted_html: None,
            in_reply_to: None,
        });
        Ok(event_id)
    }

    /// Read retained rows after a transcript cursor. The caller must already
    /// authorize access. Start with cursor zero and treat a gap as omitted data.
    pub fn snapshot_after(&self, after: u64) -> Result<Snapshot, Error> {
        let state = self.state()?;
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
                .typing_until
                .is_some_and(|expiry| expiry > Instant::now()),
            messages,
        })
    }

    fn state(&self) -> Result<MutexGuard<'_, State>, Error> {
        self.inner.state.lock().map_err(|_| Error::Transport)
    }

    fn require_origin(&self, event: &Message) -> Result<(), Error> {
        if matches!(
            event.destination.as_ref(),
            Destination::Web { session } if Arc::ptr_eq(session, &self.inner.binding)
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
    ) -> Result<Receipt, Error> {
        self.require_origin(to)?;
        check_text(plain, OUTPUT_LIMIT)?;
        if let Some(html) = formatted_html {
            check_text(html, HTML_LIMIT)?;
        }
        let mut state = self.state()?;
        let id = state.next()?;
        state.append(WebMessage {
            id,
            role: Role::Assistant,
            text: plain.to_owned(),
            formatted_html: formatted_html.map(str::to_owned),
            in_reply_to: Some(to.event_id().to_owned()),
        });
        state.typing_until = None;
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
        self.deliver(to, text, None)
    }

    async fn reply_formatted(&self, to: &Message, text: &FormattedText) -> Result<Receipt, Error> {
        if text.provider() != Provider::Web {
            return Err(Error::WrongDestination);
        }
        // The common renderer supplies the same conservative HTML subset as
        // Matrix; callers cannot construct arbitrary FormattedText values.
        let html = (text.syntax() == Syntax::MatrixHtml).then(|| text.body());
        self.deliver(to, text.plain(), html)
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

impl Typing for WebChat {
    async fn typing(&self, to: &Message) -> Result<TypingOutcome, Error> {
        self.require_origin(to)?;
        self.state()?.typing_until = Some(Instant::now() + TYPING_DURATION);
        Ok(TypingOutcome::Sent)
    }
}

#[cfg(test)]
mod tests;
