//! Telegram Bot API polling and plain-text replies.
use crate::{Destination, Error, Message, Provider, Receipt, Reply, check_text, http};
use reqwest::Client;
use serde_json::{Value, json};
use std::time::Duration;

pub struct Telegram {
    client: Client,
    origin: String,
    token: String,
    bot_id: String,
}

#[derive(Debug)]
pub struct Batch {
    pub messages: Vec<Message>,
    /// Persist this only after your app has safely handled this batch. When
    /// no events were returned, keep using the previous offset.
    pub next_offset: Option<i64>,
}

impl Telegram {
    /// Connect to Telegram's official HTTPS API. Does not send a request.
    pub fn new(token: impl Into<String>) -> Result<Self, Error> {
        let token = token.into();
        let (id, secret) = token.split_once(':').ok_or(Error::Configuration)?;
        if id.parse::<u64>().ok().filter(|id| *id > 0).is_none()
            || secret.is_empty()
            || secret.len() > 128
            || !secret
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return Err(Error::Configuration);
        }
        let bot_id = id.to_owned();
        Ok(Self {
            client: http::client(Duration::from_secs(45))?,
            origin: "https://api.telegram.org".into(),
            token,
            bot_id,
        })
    }

    fn url(&self, method: &str) -> String {
        format!("{}/bot{}/{}", self.origin, self.token, method)
    }

    /// Long-poll for ordinary messages. Do not run multiple pollers for the
    /// same bot or combine polling with an active webhook.
    pub async fn poll(&self, offset: Option<i64>, wait_seconds: u8) -> Result<Batch, Error> {
        if wait_seconds > 30 || offset.is_some_and(|offset| offset < 0) {
            return Err(Error::Configuration);
        }
        let mut body = json!({"timeout":wait_seconds,"allowed_updates":["message"]});
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
        let response = http::json(self.client.post(self.url("getUpdates")).json(&body)).await?;
        let events = response["result"].as_array().ok_or(Error::Payload)?;
        let mut batch = Batch {
            messages: vec![],
            next_offset: None,
        };
        for update in events {
            let update_id = update["update_id"]
                .as_i64()
                .filter(|id| *id >= 0)
                .ok_or(Error::Payload)?;
            let next = update_id.checked_add(1).ok_or(Error::Payload)?;
            batch.next_offset = Some(
                batch
                    .next_offset
                    .map_or(next, |previous| previous.max(next)),
            );
            if let Some(message) = self.message(update_id, &update["message"])? {
                batch.messages.push(message);
            }
        }
        Ok(batch)
    }

    fn message(&self, update_id: i64, message: &Value) -> Result<Option<Message>, Error> {
        let Some(text) = message["text"].as_str().filter(|s| !s.trim().is_empty()) else {
            return Ok(None);
        };
        if message["from"]["is_bot"] != false
            || !message["sender_chat"].is_null()
            || !message["direct_messages_topic"].is_null()
            || message["is_automatic_forward"] == true
        {
            return Ok(None);
        }
        let chat = message["chat"]["id"]
            .as_i64()
            .filter(|id| *id != 0)
            .ok_or(Error::Payload)?;
        let msg = message["message_id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or(Error::Payload)?;
        let sender = message["from"]["id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or(Error::Payload)?;
        let topic = if message["is_topic_message"] == true {
            Some(
                message["message_thread_id"]
                    .as_i64()
                    .filter(|id| *id > 0)
                    .ok_or(Error::Payload)?,
            )
        } else {
            None
        };
        Ok(Some(Message {
            provider: Provider::Telegram,
            event_id: update_id.to_string(),
            sender_id: sender.to_string(),
            conversation_id: chat.to_string(),
            thread_id: topic.map(|id| id.to_string()),
            text: text.into(),
            destination: Box::new(Destination::Telegram {
                bot: self.bot_id.clone(),
                chat,
                message: msg,
                topic,
            }),
        }))
    }
}

impl Reply for Telegram {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        let (chat, message, topic) = match to.destination.as_ref() {
            Destination::Telegram {
                bot,
                chat,
                message,
                topic,
            } if bot == &self.bot_id => (chat, message, topic),
            _ => return Err(Error::WrongDestination),
        };
        check_text(text, 4096)?;
        let mut body = json!({
            "chat_id":chat, "text":text,
            "reply_parameters":{"message_id":message,"allow_sending_without_reply":false},
            "link_preview_options":{"is_disabled":true}
        });
        if let Some(topic) = topic {
            body["message_thread_id"] = json!(topic);
        }
        let value = http::json(self.client.post(self.url("sendMessage")).json(&body)).await?;
        let id = value["result"]["message_id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or(Error::Payload)?;
        Ok(Receipt {
            message_id: id.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::server;

    #[tokio::test]
    async fn poll_and_reply_keep_topic_and_message_and_advance_ignored_updates() {
        let updates = json!({"ok":true,"result":[
            {"update_id":71,"message":{"chat":{"id":-1005},"from":{"id":92,"is_bot":false},
                "message_id":11,"is_topic_message":true,"message_thread_id":8,"text":"ping"}},
            {"update_id":72,"message":{"chat":{"id":-1005},"from":{"id":10,"is_bot":true},
                "message_id":12,"text":"ignore me"}}
        ]});
        let (url, calls) = server(vec![
            (200, "", updates.to_string()),
            (
                200,
                "",
                json!({"ok":true,"result":{"message_id":13}}).to_string(),
            ),
        ]);
        let mut bot = Telegram::new("10:fixture").unwrap();
        bot.origin = url;
        let batch = bot.poll(Some(71), 1).await.unwrap();
        assert_eq!(batch.next_offset, Some(73));
        assert_eq!(batch.messages.len(), 1);
        let incoming = &batch.messages[0];
        assert_eq!(incoming.thread_id(), Some("8"));
        assert_eq!(incoming.sender_id(), "92");
        assert_eq!(incoming.text(), "ping");
        let another = Telegram::new("11:fixture").unwrap();
        assert_eq!(
            another.reply(incoming, "blocked").await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            bot.reply(incoming, &"😀".repeat(2050)).await,
            Err(Error::TextLimit)
        );
        assert_eq!(
            bot.reply(incoming, "plain <text>")
                .await
                .unwrap()
                .message_id,
            "13"
        );
        let poll = calls.recv().unwrap();
        assert!(poll.request.starts_with("POST /bot10:fixture/getUpdates "));
        assert!(
            !poll
                .headers
                .iter()
                .any(|line| line.to_ascii_lowercase().starts_with("authorization:"))
        );
        assert_eq!(poll.body["offset"], 71);
        assert_eq!(poll.body["allowed_updates"], json!(["message"]));
        let reply = calls.recv().unwrap();
        assert!(
            reply
                .request
                .starts_with("POST /bot10:fixture/sendMessage ")
        );
        assert_eq!(reply.body["chat_id"], -1005);
        assert_eq!(reply.body["message_thread_id"], 8);
        assert_eq!(reply.body["reply_parameters"]["message_id"], 11);
        assert_eq!(
            reply.body["reply_parameters"]["allow_sending_without_reply"],
            false
        );
        assert!(reply.body.get("parse_mode").is_none());
        assert_eq!(reply.body["text"], "plain <text>");
    }

    #[tokio::test]
    async fn does_not_retry_or_expose_token_in_rate_limit_and_redirect_errors() {
        let (url, calls) = server(vec![
            (429, "Retry-After: 7\r\n", "{}".into()),
            (
                302,
                "Location: https://invalid.example/credential\r\n",
                "{}".into(),
            ),
        ]);
        let mut bot = Telegram::new("10:fixture").unwrap();
        bot.origin = url;
        assert_eq!(
            bot.poll(None, 1).await.unwrap_err(),
            Error::RateLimited {
                retry_after_seconds: Some(7)
            }
        );
        let error = bot.poll(None, 1).await.unwrap_err();
        assert_eq!(error, Error::Rejected(302));
        assert!(!format!("{error:?} {error}").contains("fixture"));
        assert_eq!(calls.iter().count(), 2);
    }
}
