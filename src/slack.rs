//! Slack Events API verification and Web API replies.
use crate::{Destination, Error, Message, Provider, Receipt, Reply, check_text, http};
use hmac::{Hmac, Mac};
use reqwest::Client;
use serde_json::{Value, json};
use sha2::Sha256;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct Slack {
    client: Client,
    origin: String,
    token: String,
    signing_secret: String,
    workspace: String,
    app: String,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum Ingress {
    /// Respond with HTTP 200 and this value as the plain response body.
    Challenge(String),
    /// A text message. Acknowledge promptly, process independently, and use
    /// the event ID to deduplicate retries.
    Message(Message),
    /// An authentic but unsupported event; acknowledge without processing.
    Ignored,
}

impl Slack {
    /// Set up one app installation. Does not send a request.
    pub fn new(
        token: impl Into<String>,
        signing_secret: impl Into<String>,
        workspace_id: impl Into<String>,
        app_id: impl Into<String>,
    ) -> Result<Self, Error> {
        let token = token.into();
        let signing_secret = signing_secret.into();
        let workspace = workspace_id.into();
        let app = app_id.into();
        if !token.starts_with("xoxb-")
            || token.len() <= 5
            || !token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || signing_secret.trim().is_empty()
            || !id(&workspace)
            || !id(&app)
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            client: http::client(Duration::from_secs(20))?,
            origin: "https://slack.com".into(),
            token,
            signing_secret,
            workspace,
            app,
        })
    }

    /// Verify the original, undecoded HTTP body and Slack headers before
    /// parsing. This rejects timestamps more than five minutes away. Your app
    /// is still responsible for replay deduplication within that window.
    pub fn event(&self, timestamp: &str, signature: &str, body: &[u8]) -> Result<Ingress, Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Authentication)?
            .as_secs();
        self.event_at(timestamp, signature, body, now)
    }

    fn event_at(
        &self,
        timestamp: &str,
        signature: &str,
        body: &[u8],
        now: u64,
    ) -> Result<Ingress, Error> {
        if body.len() > 256 * 1024 {
            return Err(Error::Payload);
        }
        if timestamp.is_empty()
            || timestamp.len() > 20
            || !timestamp.bytes().all(|b| b.is_ascii_digit())
            || timestamp
                .parse::<u64>()
                .ok()
                .is_none_or(|time| time.abs_diff(now) > 300)
        {
            return Err(Error::Authentication);
        }
        let supplied = decode_signature(signature).ok_or(Error::Authentication)?;
        let mut mac = Hmac::<Sha256>::new_from_slice(self.signing_secret.as_bytes())
            .map_err(|_| Error::Configuration)?;
        mac.update(b"v0:");
        mac.update(timestamp.as_bytes());
        mac.update(b":");
        mac.update(body);
        mac.verify_slice(&supplied)
            .map_err(|_| Error::Authentication)?;
        let payload: Value = serde_json::from_slice(body).map_err(|_| Error::Payload)?;
        match payload["type"].as_str() {
            Some("url_verification") => {
                let challenge = payload["challenge"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(Error::Payload)?;
                Ok(Ingress::Challenge(challenge.into()))
            }
            Some("event_callback") => self.message(&payload),
            _ => Ok(Ingress::Ignored),
        }
    }

    fn message(&self, payload: &Value) -> Result<Ingress, Error> {
        if payload["team_id"] != self.workspace || payload["api_app_id"] != self.app {
            return Err(Error::WrongDestination);
        }
        let event = &payload["event"];
        if event["type"] != "message"
            || !event["subtype"].is_null()
            || !event["bot_id"].is_null()
            || !event["app_id"].is_null()
        {
            return Ok(Ingress::Ignored);
        }
        let Some(text) = event["text"].as_str().filter(|s| !s.trim().is_empty()) else {
            return Ok(Ingress::Ignored);
        };
        let event_id = required_id(&payload["event_id"])?;
        let actor = required_id(&event["user"])?;
        let channel = required_id(&event["channel"])?;
        let root = match event.get("thread_ts") {
            Some(root) => required_timestamp(root)?,
            None => required_timestamp(&event["ts"])?,
        };
        Ok(Ingress::Message(Message {
            provider: Provider::Slack,
            event_id: event_id.into(),
            sender_id: actor.into(),
            conversation_id: channel.into(),
            thread_id: Some(root.into()),
            text: text.into(),
            destination: Box::new(Destination::Slack {
                team: self.workspace.clone(),
                app: self.app.clone(),
                channel: channel.into(),
                root: root.into(),
            }),
        }))
    }
}

fn id(text: &str) -> bool {
    !text.is_empty() && text.len() <= 64 && text.bytes().all(|c| c.is_ascii_alphanumeric())
}

fn required_id(value: &Value) -> Result<&str, Error> {
    value.as_str().filter(|s| id(s)).ok_or(Error::Payload)
}

fn valid_timestamp(s: &str) -> bool {
    s.len() <= 32
        && s.split_once('.').is_some_and(|(a, b)| {
            !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
        })
}

fn required_timestamp(value: &Value) -> Result<&str, Error> {
    value
        .as_str()
        .filter(|s| valid_timestamp(s))
        .ok_or(Error::Payload)
}

fn decode_signature(signature: &str) -> Option<[u8; 32]> {
    let hex = signature.strip_prefix("v0=")?.as_bytes();
    if hex.len() != 64 {
        return None;
    }
    let mut result = [0; 32];
    fn nibble(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    for (i, pair) in hex.as_chunks::<2>().0.iter().enumerate() {
        result[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(result)
}

impl crate::Typing for Slack {
    async fn typing(&self, to: &Message) -> Result<crate::TypingOutcome, Error> {
        match to.destination.as_ref() {
            Destination::Slack { team, app, .. } if team == &self.workspace && app == &self.app => {
                // Events API/Web API connector, not a legacy RTM session.
                Ok(crate::TypingOutcome::Unsupported)
            }
            _ => Err(Error::WrongDestination),
        }
    }
}

impl Reply for Slack {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        self.send_reply(to, text, false).await
    }

    #[cfg(feature = "formatting")]
    async fn reply_formatted(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        if text.provider() != Provider::Slack {
            return Err(Error::WrongDestination);
        }
        self.send_reply(to, text.body(), true).await
    }

    #[cfg(feature = "formatting")]
    fn supports_edits(&self) -> bool {
        true
    }

    #[cfg(feature = "formatting")]
    async fn edit_formatted(
        &self,
        to: &Message,
        posted: &crate::PostedReply,
        text: &crate::format::FormattedText,
    ) -> Result<(), Error> {
        posted.validate(to)?;
        let (channel, _) = self.reply_destination(to)?;
        if text.provider() != Provider::Slack {
            return Err(Error::WrongDestination);
        }
        let ts = posted.message_id();
        if !valid_timestamp(ts) {
            return Err(Error::Payload);
        }
        check_text(text.body(), 4000)?;
        // Updating the existing timestamp retains its thread; don't supply
        // thread_ts, reset mention parsing, or promote it to the channel.
        let body = json!({
            "channel": channel, "ts": ts, "text": text.body(),
            "parse": "none", "link_names": false, "reply_broadcast": false
        });
        let value = http::json(
            self.client
                .post(format!("{}/api/chat.update", self.origin))
                .bearer_auth(&self.token)
                .json(&body),
        )
        .await?;
        if value["channel"].as_str() != Some(channel) || value["ts"].as_str() != Some(ts) {
            return Err(Error::Payload);
        }
        Ok(())
    }
}

impl Slack {
    fn reply_destination<'a>(&self, to: &'a Message) -> Result<(&'a str, &'a str), Error> {
        match to.destination.as_ref() {
            Destination::Slack {
                team,
                app,
                channel,
                root,
            } if team == &self.workspace && app == &self.app => Ok((channel, root)),
            _ => Err(Error::WrongDestination),
        }
    }

    async fn send_reply(&self, to: &Message, text: &str, mrkdwn: bool) -> Result<Receipt, Error> {
        let (channel, root) = self.reply_destination(to)?;
        check_text(text, 4000)?;
        // Encode Slack's control characters so reply text cannot become
        // a structured mention or a labeled link.
        let escaped;
        let text = if mrkdwn {
            text
        } else {
            escaped = text
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            &escaped
        };
        let body = json!({"channel":channel,"thread_ts":root,"text":text,
            "mrkdwn":mrkdwn,"parse":"none","link_names":false,"unfurl_links":false,"unfurl_media":false});
        let value = http::json(
            self.client
                .post(format!("{}/api/chat.postMessage", self.origin))
                .bearer_auth(&self.token)
                .json(&body),
        )
        .await?;
        Ok(Receipt {
            message_id: required_timestamp(&value["ts"])?.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::server;
    const TIME: u64 = 1_531_420_618;

    fn signature(body: &[u8]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(b"test-signing-key").unwrap();
        mac.update(b"v0:1531420618:");
        mac.update(body);
        let tag = mac.finalize().into_bytes();
        let mut signature = "v0=".to_string();
        for b in tag {
            use std::fmt::Write;
            write!(signature, "{b:02x}").unwrap();
        }
        signature
    }

    fn fixture() -> Value {
        json!({"type":"event_callback","team_id":"T10","api_app_id":"A20","event_id":"Ev30",
            "event":{"type":"message","text":"ping","channel":"C40","user":"U50","ts":"168000.0002","thread_ts":"168000.0001"}})
    }

    fn event(bot: &Slack, payload: Value) -> Result<Ingress, Error> {
        let bytes = serde_json::to_vec(&payload).unwrap();
        bot.event_at("1531420618", &signature(&bytes), &bytes, TIME)
    }

    #[tokio::test]
    async fn signed_message_replies_to_root_and_checks_installation() {
        let (url, calls) = server(vec![(
            200,
            "",
            json!({"ok":true,"ts":"168000.0003"}).to_string(),
        )]);
        let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = url;
        let Ingress::Message(incoming) = event(&bot, fixture()).unwrap() else {
            panic!("missing text event");
        };
        assert_eq!(incoming.event_id(), "Ev30");
        assert_eq!(incoming.conversation_id(), "C40");
        assert_eq!(incoming.thread_id(), Some("168000.0001"));
        let different = Slack::new("xoxb-other", "test-signing-key", "T11", "A20").unwrap();
        assert_eq!(
            different.reply(&incoming, "blocked").await,
            Err(Error::WrongDestination)
        );
        let wrong = event(&different, fixture()).unwrap_err();
        assert_eq!(wrong, Error::WrongDestination);
        assert_eq!(
            bot.reply(&incoming, "plain *text* <@U99> &")
                .await
                .unwrap()
                .message_id,
            "168000.0003"
        );
        let call = calls.recv().unwrap();
        assert!(call.request.starts_with("POST /api/chat.postMessage "));
        assert!(
            call.headers
                .iter()
                .any(|line| line.eq_ignore_ascii_case("authorization: Bearer xoxb-test"))
        );
        assert_eq!(call.body["thread_ts"], "168000.0001");
        assert_eq!(call.body["channel"], "C40");
        assert_eq!(call.body["mrkdwn"], false);
        assert_eq!(call.body["text"], "plain *text* &lt;@U99&gt; &amp;");
    }

    #[tokio::test]
    async fn generic_response_and_tool_preview_use_slack_markup_in_the_original_thread() {
        use crate::{
            Chat,
            format::{ToolPreview, ToolStatus},
        };
        let response = (200, "", json!({"ok":true,"ts":"168000.0003"}).to_string());
        let (origin, calls) = server(vec![response.clone(), response]);
        let mut slack = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        slack.origin = origin;
        let Ingress::Message(incoming) = event(&slack, fixture()).unwrap() else {
            panic!("missing signed message");
        };
        slack
            .respond(&incoming, "**Ready** `BUILD_OK` <@U99>")
            .await
            .unwrap();
        slack
            .show_tool(
                &incoming,
                "exec_command",
                ToolStatus::Completed,
                ToolPreview {
                    command: Some("cargo test --locked"),
                    ..ToolPreview::default()
                },
            )
            .await
            .unwrap();
        let reply = calls.recv().unwrap();
        let tool = calls.recv().unwrap();
        for call in [&reply, &tool] {
            assert_eq!(call.body["channel"], "C40");
            assert_eq!(call.body["thread_ts"], "168000.0001");
            assert_eq!(call.body["mrkdwn"], true);
            assert_eq!(call.body["link_names"], false);
        }
        let text = reply.body["text"].as_str().unwrap();
        assert!(text.starts_with("*Ready* `BUILD_OK` "));
        assert!(text.contains("&lt;") && !text.contains("<@U99>"));
        let text = tool.body["text"].as_str().unwrap();
        assert!(text.contains("💻 Terminal") && text.contains("cargo test --locked"));
        assert!(!text.contains("Output"));
    }

    #[test]
    fn signature_gate_challenge_root_message_and_bot_filter() {
        let bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        let bytes = br#"{"type":"url_verification","challenge":"test-proof"}"#;
        let signed = signature(bytes);
        assert_eq!(
            signed,
            "v0=c889883230db6a6b0db112ba692d62e4ebf0e438417f1f48367f1f7f1c029803"
        );
        assert!(
            matches!(bot.event_at("1531420618", &signed, bytes, TIME).unwrap(), Ingress::Challenge(challenge) if challenge == "test-proof")
        );
        assert_eq!(
            bot.event_at("1531420618", &signed, bytes, TIME + 301)
                .unwrap_err(),
            Error::Authentication
        );
        assert_eq!(
            bot.event_at("1531420618", &signed, bytes, TIME - 301)
                .unwrap_err(),
            Error::Authentication
        );
        assert_eq!(
            bot.event_at("1531420618", &signed, b"{}", TIME)
                .unwrap_err(),
            Error::Authentication
        );
        let mut root = fixture();
        root["event"].as_object_mut().unwrap().remove("thread_ts");
        let Ingress::Message(incoming) = event(&bot, root.clone()).unwrap() else {
            panic!("missing root");
        };
        assert_eq!(incoming.thread_id(), Some("168000.0002"));
        root["event"]["bot_id"] = json!("B90");
        assert!(matches!(event(&bot, root).unwrap(), Ingress::Ignored));
    }

    #[tokio::test]
    async fn events_api_typing_does_not_post_to_slack() {
        use crate::{Typing, TypingOutcome};
        let (url, calls) = server(vec![]);
        let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = url.clone();
        let mut other = Slack::new("xoxb-test", "test-signing-key", "T11", "A20").unwrap();
        other.origin = url;
        let Ingress::Message(incoming) = event(&bot, fixture()).unwrap() else {
            panic!("missing text event");
        };
        assert_eq!(other.typing(&incoming).await, Err(Error::WrongDestination));
        assert_eq!(bot.typing(&incoming).await, Ok(TypingOutcome::Unsupported));
        assert!(calls.try_recv().is_err());
    }

    #[tokio::test]
    async fn edits_only_the_posted_slack_reply_without_reposting() {
        let (origin, calls) = server(vec![
            (
                200,
                "",
                json!({"ok":true,"channel":"C40","ts":"168000.0003"}).to_string(),
            ),
            (
                200,
                "",
                json!({"ok":false,"error":"message_not_found"}).to_string(),
            ),
        ]);
        let mut bot = Slack::new("xoxb-test", "test-signing-key", "T10", "A20").unwrap();
        bot.origin = origin.clone();
        let mut other_bot = Slack::new("xoxb-test", "test-signing-key", "T11", "A20").unwrap();
        other_bot.origin = origin;
        let Ingress::Message(to) = event(&bot, fixture()).unwrap() else {
            panic!("expected message");
        };
        let mut different = fixture();
        different["event"]["thread_ts"] = json!("168000.0123");
        let Ingress::Message(wrong_thread) = event(&bot, different).unwrap() else {
            panic!("expected message");
        };
        let posted = crate::PostedReply::new(
            &to,
            Receipt {
                message_id: "168000.0003".into(),
            },
        );
        let text = crate::format::render(Provider::Slack, "**Complete** <@U99>");
        assert!(bot.supports_edits());
        assert_eq!(
            bot.edit_formatted(&wrong_thread, &posted, &text).await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            other_bot.edit_formatted(&to, &posted, &text).await,
            Err(Error::WrongDestination)
        );
        let formatted_for_telegram = crate::format::render(Provider::Telegram, "wrong");
        assert_eq!(
            bot.edit_formatted(&to, &posted, &formatted_for_telegram)
                .await,
            Err(Error::WrongDestination)
        );
        bot.edit_formatted(&to, &posted, &text).await.unwrap();
        assert_eq!(
            bot.edit_formatted(&to, &posted, &text).await,
            Err(Error::ProviderRejected)
        );
        for call in calls.iter() {
            assert!(call.request.starts_with("POST /api/chat.update "));
            assert!(
                call.headers
                    .iter()
                    .any(|line| line.eq_ignore_ascii_case("authorization: Bearer xoxb-test"))
            );
            assert_eq!(
                call.body,
                json!({
                    "channel":"C40","ts":"168000.0003","text":"*Complete* &lt;@U99&gt;",
                    "parse":"none","link_names":false,"reply_broadcast":false
                })
            );
        }
    }
}
