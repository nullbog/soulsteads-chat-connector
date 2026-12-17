//! Discord bot transport. Uses Discord's public Gateway and REST endpoints.
use crate::{Destination, Error, Message, Provider, Receipt, Reply, check_text, http};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::{net::TcpStream, sync::mpsc, task::JoinHandle, time::Instant};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message as Frame, protocol::WebSocketConfig},
};

const GATEWAY: &str = "wss://gateway.discord.gg/?v=10&encoding=json";
const API: &str = "https://discord.com/api/v10";
const FRAME_LIMIT: usize = 2 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(15);
const QUEUE_CAPACITY: usize = 64;
const DIRECT_MESSAGES: u64 = 1 << 12;
const GUILD_MESSAGES: u64 = 1 << 9;
const MESSAGE_CONTENT: u64 = 1 << 15;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Use direct messages by default. Reading ordinary server messages requires
/// Discord's Message Content intent to be enabled for the bot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    DirectMessages,
    DirectAndGuildMessages,
}

impl Scope {
    fn intents(self) -> u64 {
        DIRECT_MESSAGES
            | match self {
                Self::DirectMessages => 0,
                Self::DirectAndGuildMessages => GUILD_MESSAGES | MESSAGE_CONTENT,
            }
    }
}

pub struct Discord {
    bot_id: String,
    token: String,
    client: reqwest::Client,
    api: String,
}

impl Discord {
    /// Supply a bot token and the expected bot user ID from your own settings.
    /// The ID is compared with the authenticated READY event before accepting
    /// any message. User account tokens are not supported.
    pub fn new(token: impl Into<String>, bot_id: impl Into<String>) -> Result<Self, Error> {
        let token = token.into();
        let bot_id = bot_id.into();
        if token.is_empty()
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            || !valid_id(&bot_id)
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            bot_id,
            token,
            client: http::client(IO_TIMEOUT)?,
            api: API.into(),
        })
    }

    /// Open one unsharded Gateway connection. The driver handles heartbeats
    /// while the caller works. No automatic reconnect, resume, or replay.
    pub async fn connect(&self, scope: Scope) -> Result<Gateway, Error> {
        self.connect_to(GATEWAY, scope).await
    }

    async fn connect_to(&self, endpoint: &str, scope: Scope) -> Result<Gateway, Error> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(FRAME_LIMIT))
            .max_frame_size(Some(FRAME_LIMIT));
        let (mut socket, _) = tokio::time::timeout(
            IO_TIMEOUT,
            connect_async_with_config(endpoint, Some(config), false),
        )
        .await
        .map_err(|_| Error::GatewayTimeout)?
        .map_err(|_| Error::Transport)?;
        let hello = tokio::time::timeout(IO_TIMEOUT, receive(&mut socket))
            .await
            .map_err(|_| Error::GatewayTimeout)??;
        let interval = hello["d"]["heartbeat_interval"]
            .as_u64()
            .filter(|ms| (1..=300_000).contains(ms))
            .ok_or(Error::Payload)?;
        if hello["op"] != 10 {
            return Err(Error::Payload);
        }
        transmit(
            &mut socket,
            json!({
                "op": 2,
                "d": {
                    "token": self.token,
                    "intents": scope.intents(),
                    "properties": {"os": std::env::consts::OS, "browser": "soulsteads-chat", "device": "soulsteads-chat"}
                }
            }),
        )
        .await?;
        let (events, inbox) = mpsc::channel(QUEUE_CAPACITY);
        let driver = tokio::spawn(drive(socket, self.bot_id.clone(), scope, interval, events));
        Ok(Gateway {
            inbox,
            driver: Some(driver),
        })
    }
}

/// A bounded stream of authenticated Discord messages, ordered by receipt.
/// Retain and process `Message` to reply; treat all its text as untrusted.
pub struct Gateway {
    inbox: mpsc::Receiver<Message>,
    driver: Option<JoinHandle<Result<(), Error>>>,
}

impl Gateway {
    /// Wait for the next event. After a terminal error, drop this connection.
    /// Cancelling this wait does not cancel the heartbeat driver.
    pub async fn next_message(&mut self) -> Result<Message, Error> {
        if let Some(message) = self.inbox.recv().await {
            return Ok(message);
        }
        if let Some(driver) = &mut self.driver {
            let result = driver.await;
            self.driver = None;
            result.map_err(|_| Error::GatewayClosed(None))??;
        }
        Err(Error::GatewayClosed(None))
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        if let Some(driver) = &self.driver {
            driver.abort();
        }
    }
}

impl Reply for Discord {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        let (channel, message) = match to.destination.as_ref() {
            Destination::Discord {
                bot,
                channel,
                message,
            } if bot == &self.bot_id => (channel, message),
            _ => return Err(Error::WrongDestination),
        };
        check_text(text, 2000)?;
        let mut authorization =
            reqwest::header::HeaderValue::from_str(&format!("Bot {}", self.token))
                .map_err(|_| Error::Configuration)?;
        authorization.set_sensitive(true);
        let result = http::body_json(
            self.client
                .post(format!("{}/channels/{channel}/messages", self.api))
                .header(reqwest::header::AUTHORIZATION, authorization)
                .json(&json!({
                    "content": text,
                    "flags": 4,
                    "allowed_mentions": {"parse": [], "replied_user": false},
                    "message_reference": {"message_id": message, "channel_id": channel, "fail_if_not_exists": true}
                })),
        )
        .await?;
        let id = id(&result["id"]).ok_or(Error::Payload)?;
        Ok(Receipt {
            message_id: id.into(),
        })
    }
}

fn valid_id(value: &str) -> bool {
    !value.starts_with('0')
        && !value.is_empty()
        && value.bytes().all(|b| b.is_ascii_digit())
        && value.parse::<u64>().is_ok()
}

fn id(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| valid_id(value))
}

fn message(d: &Value, bot_id: &str, scope: Scope) -> Option<Message> {
    if !matches!(d["type"].as_u64(), Some(0 | 19))
        || !d["webhook_id"].is_null()
        || d["author"]["bot"] == true
        || d["author"]["system"] == true
        || (!d["guild_id"].is_null() && scope == Scope::DirectMessages)
    {
        return None;
    }
    let sender = id(&d["author"]["id"])?;
    let channel = id(&d["channel_id"])?;
    let event = id(&d["id"])?;
    let text = d["content"].as_str()?;
    if sender == bot_id || text.trim().is_empty() {
        return None;
    }
    Some(Message {
        provider: Provider::Discord,
        event_id: event.into(),
        sender_id: sender.into(),
        conversation_id: channel.into(),
        // Discord threads are themselves channels. MESSAGE_CREATE doesn't
        // distinguish them reliably without a separate channel cache.
        thread_id: None,
        text: text.into(),
        destination: Box::new(Destination::Discord {
            bot: bot_id.into(),
            channel: channel.into(),
            message: event.into(),
        }),
    })
}

async fn receive(socket: &mut Socket) -> Result<Value, Error> {
    loop {
        match socket.next().await {
            Some(Ok(Frame::Text(text))) => {
                return serde_json::from_str(&text).map_err(|_| Error::Payload);
            }
            Some(Ok(Frame::Close(close))) => {
                return Err(Error::GatewayClosed(close.map(|frame| frame.code.into())));
            }
            Some(Ok(Frame::Ping(_))) => {
                // Tungstenite queued the Pong when reading the Ping.
                tokio::time::timeout(IO_TIMEOUT, socket.flush())
                    .await
                    .map_err(|_| Error::GatewayTimeout)?
                    .map_err(|_| Error::Transport)?;
            }
            Some(Ok(Frame::Pong(_))) => {}
            Some(Ok(_)) => return Err(Error::Payload),
            Some(Err(_)) | None => return Err(Error::GatewayClosed(None)),
        }
    }
}

async fn transmit(socket: &mut Socket, payload: Value) -> Result<(), Error> {
    tokio::time::timeout(
        IO_TIMEOUT,
        socket.send(Frame::Text(payload.to_string().into())),
    )
    .await
    .map_err(|_| Error::GatewayTimeout)?
    .map_err(|_| Error::Transport)
}

async fn drive(
    mut socket: Socket,
    bot_id: String,
    scope: Scope,
    interval_ms: u64,
    events: mpsc::Sender<Message>,
) -> Result<(), Error> {
    let period = Duration::from_millis(interval_ms);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let jitter = (now.as_nanos() % (u128::from(interval_ms) * 1_000_000)) as u64;
    let mut heartbeats =
        tokio::time::interval_at(Instant::now() + Duration::from_nanos(jitter), period);
    heartbeats.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let ready_deadline = Instant::now() + IO_TIMEOUT;
    let (mut ready, mut waiting_for_ack, mut sequence) = (false, false, None::<u64>);
    loop {
        tokio::select! {
            _ = events.closed() => return Ok(()),
            _ = tokio::time::sleep_until(ready_deadline), if !ready => return Err(Error::GatewayTimeout),
            _ = heartbeats.tick() => {
                if waiting_for_ack {
                    return Err(Error::GatewayTimeout);
                }
                transmit(&mut socket, json!({"op":1,"d":sequence})).await?;
                waiting_for_ack = true;
            }
            packet = receive(&mut socket) => {
                let packet = packet?;
                match packet["op"].as_u64().ok_or(Error::Payload)? {
                    0 => {
                        sequence = Some(packet["s"].as_u64().ok_or(Error::Payload)?);
                        match packet["t"].as_str() {
                            Some("READY") => {
                                if id(&packet["d"]["user"]["id"]) != Some(bot_id.as_str()) {
                                    return Err(Error::Authentication);
                                }
                                ready = true;
                            }
                            Some("MESSAGE_CREATE") if ready => {
                                if let Some(event) = message(&packet["d"], &bot_id, scope) {
                                    events.try_send(event).map_err(|error| match error {
                                        mpsc::error::TrySendError::Full(_) => Error::GatewayBackpressure,
                                        mpsc::error::TrySendError::Closed(_) => Error::GatewayClosed(None),
                                    })?;
                                }
                            }
                            _ => {}
                        }
                    }
                    1 => {
                        transmit(&mut socket, json!({"op":1,"d":sequence})).await?;
                        if !waiting_for_ack {
                            // Give an off-cycle heartbeat a full ACK window.
                            // Don't extend a window already waiting on an ACK.
                            heartbeats.reset();
                        }
                        waiting_for_ack = true;
                    }
                    7 | 9 => return Err(Error::GatewayClosed(None)),
                    11 => waiting_for_ack = false,
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
