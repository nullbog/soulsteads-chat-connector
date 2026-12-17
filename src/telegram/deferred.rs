//! Versioned, authenticated Telegram reply targets.
use super::Telegram;
use crate::{Destination, Error, Message, Provider, Receipt, check_text, format};
use hmac::{Hmac, Mac};
use sha2::Sha256;

const MAX_TARGET_BYTES: usize = 192;
const VERSION: &str = "telegram-reply-v1";
type Signer = Hmac<Sha256>;

fn signer(key: &[u8; 32], payload: &str) -> Signer {
    let mut mac = Signer::new_from_slice(key).expect("fixed-length HMAC key");
    mac.update(payload.as_bytes());
    mac
}

fn tag(value: &str) -> Result<[u8; 32], Error> {
    let raw = value.as_bytes();
    if raw.len() != 64 {
        return Err(Error::Authentication);
    }
    let nibble = |b| match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        _ => Err(Error::Authentication),
    };
    let mut tag = [0; 32];
    for (i, pair) in raw.as_chunks::<2>().0.iter().enumerate() {
        tag[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Ok(tag)
}

impl Telegram {
    /// Save the original Telegram destination for a later reply, including
    /// across process restarts. Call only after your app admits the message.
    ///
    /// Supply a persistent, random 32-byte key unique to this installation,
    /// stored separately from pending jobs. The handle is authenticated, not
    /// encrypted: it holds routing IDs, but no bot token or message text.
    /// Treat it as private and opaque. The caller owns expiry and replay control.
    pub fn seal_reply(&self, to: &Message, key: &[u8; 32]) -> Result<String, Error> {
        let (bot, chat, message, topic) = match to.destination.as_ref() {
            Destination::Telegram {
                bot,
                chat,
                message,
                topic,
                ..
            } if bot == &self.bot_id => (bot, chat, message, topic),
            _ => return Err(Error::WrongDestination),
        };
        let topic = topic.unwrap_or(0);
        let payload = format!("{VERSION}:{bot}:{chat}:{message}:{topic}");
        let tag = signer(key, &payload).finalize().into_bytes();
        Ok(format!("{payload}.{tag:x}"))
    }

    /// Send through the same bot to the original chat, message and forum topic.
    ///
    /// Use the installation key that created the handle. Invalid, modified,
    /// or wrong-bot handles make no provider request. Handles are reusable:
    /// record send attempts and receipts in your app, and don't replay an
    /// attempt whose result is unknown. There is no automatic retry or fallback.
    pub async fn reply_to_sealed(
        &self,
        sealed: &str,
        key: &[u8; 32],
        text: &str,
    ) -> Result<Receipt, Error> {
        let (chat, message, topic) = self.open_reply_target(sealed, key)?;
        self.send_reply(chat, message, topic, text, false).await
    }

    /// The formatted counterpart to [Telegram::reply_to_sealed]. Translate
    /// raw agent Markdown to Telegram HTML and send it to the authenticated
    /// original message and topic. No in-memory event object is required.
    pub async fn respond_to_sealed(
        &self,
        sealed: &str,
        key: &[u8; 32],
        agent_text: &str,
    ) -> Result<Receipt, Error> {
        let (chat, message, topic) = self.open_reply_target(sealed, key)?;
        let text = format::render(Provider::Telegram, agent_text);
        check_text(text.plain(), 4096)?;
        self.send_reply(chat, message, topic, text.body(), true)
            .await
    }

    fn open_reply_target(
        &self,
        sealed: &str,
        key: &[u8; 32],
    ) -> Result<(i64, i64, Option<i64>), Error> {
        if sealed.len() > MAX_TARGET_BYTES {
            return Err(Error::Authentication);
        }
        let (payload, signature) = sealed.rsplit_once('.').ok_or(Error::Authentication)?;
        signer(key, payload)
            .verify_slice(&tag(signature)?)
            .map_err(|_| Error::Authentication)?;

        let mut fields = payload.split(':');
        if fields.next() != Some(VERSION) {
            return Err(Error::Payload);
        }
        if fields.next() != Some(self.bot_id.as_str()) {
            return Err(Error::WrongDestination);
        }
        let mut integer = || {
            fields
                .next()
                .and_then(|value| value.parse::<i64>().ok())
                .ok_or(Error::Payload)
        };
        let (chat, message, topic) = (integer()?, integer()?, integer()?);
        if fields.next().is_some() || chat == 0 || message <= 0 || topic < 0 {
            return Err(Error::Payload);
        }
        Ok((chat, message, (topic != 0).then_some(topic)))
    }
}
