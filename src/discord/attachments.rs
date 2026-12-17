use super::{Discord, id};
use crate::{
    Attachment, AttachmentChat, AttachmentFuture, AttachmentInfo, Destination, Error,
    MAX_ATTACHMENT_BYTES, Message, Receipt, check_text, http,
};
use reqwest::{Url, header, multipart};
use serde_json::{Value, json};

/// A Discord Gateway attachment, not an arbitrary download destination.
#[derive(Clone)]
pub(crate) struct DiscordAttachment {
    info: AttachmentInfo,
    url: Url,
}

impl std::fmt::Debug for DiscordAttachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscordAttachment")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl DiscordAttachment {
    pub(super) fn parse(value: &Value) -> Option<Self> {
        let filename = value["filename"].as_str()?;
        let size = usize::try_from(value["size"].as_u64()?).ok()?;
        if !crate::attachment::valid_filename(filename) || size > MAX_ATTACHMENT_BYTES {
            return None;
        }
        let url = Url::parse(value["url"].as_str()?).ok()?;
        if url.scheme() != "https"
            || !matches!(
                url.host_str(),
                Some("cdn.discordapp.com" | "media.discordapp.net")
            )
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || !url.path().starts_with("/attachments/")
        {
            return None;
        }
        Some(Self {
            info: AttachmentInfo {
                filename: filename.into(),
                size,
            },
            url,
        })
    }

    pub(crate) fn info(&self) -> AttachmentInfo {
        self.info.clone()
    }

    async fn download(&self, client: &reqwest::Client) -> Result<Attachment, Error> {
        // The client never follows redirects or supplies default authorization.
        let mut response = http::checked(client.get(self.url.clone())).await?;
        if response
            .content_length()
            .is_some_and(|size| size > MAX_ATTACHMENT_BYTES as u64)
        {
            return Err(Error::AttachmentLimit);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
            if chunk.len() > MAX_ATTACHMENT_BYTES - bytes.len() {
                return Err(Error::AttachmentLimit);
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.len() != self.info.size {
            return Err(Error::Payload);
        }
        Attachment::new(self.info.filename.clone(), bytes)
    }
}

impl AttachmentChat for Discord {
    fn receive_attachment<'a>(
        &'a self,
        message: &'a Message,
    ) -> AttachmentFuture<'a, Option<Attachment>> {
        Box::pin(async move {
            match message.destination.as_ref() {
                Destination::Discord {
                    bot, attachment, ..
                } if bot == &self.bot_id => match attachment {
                    Some(file) => file.download(&self.client).await.map(Some),
                    None => Ok(None),
                },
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
        Box::pin(async move {
            let (channel, message) = match to.destination.as_ref() {
                Destination::Discord {
                    bot,
                    channel,
                    message,
                    ..
                } if bot == &self.bot_id => (channel, message),
                _ => return Err(Error::WrongDestination),
            };
            if !text.is_empty() {
                check_text(text, 2000)?;
            }
            let mut payload = json!({
                "flags": 4,
                "allowed_mentions": {"parse": [], "replied_user": false},
                "message_reference": {"message_id": message, "channel_id": channel, "fail_if_not_exists": true},
                "attachments": [{"id": 0, "filename": attachment.filename()}]
            });
            if !text.is_empty() {
                payload["content"] = json!(text);
            }
            let file = multipart::Part::bytes(attachment.bytes().to_vec())
                .file_name(attachment.filename().to_owned())
                .mime_str(attachment.content_type())
                .map_err(|_| Error::Payload)?;
            let form = multipart::Form::new()
                .text("payload_json", payload.to_string())
                .part("files[0]", file);
            let mut authorization = header::HeaderValue::from_str(&format!("Bot {}", self.token))
                .map_err(|_| Error::Configuration)?;
            authorization.set_sensitive(true);
            let result = http::body_json(
                self.client
                    .post(format!("{}/channels/{channel}/messages", self.api))
                    .header(header::AUTHORIZATION, authorization)
                    .multipart(form),
            )
            .await?;
            let message_id = id(&result["id"]).ok_or(Error::Payload)?;
            if id(&result["channel_id"]) != Some(channel.as_str()) {
                return Err(Error::Payload);
            }
            Ok(Receipt {
                message_id: message_id.into(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discord::{Scope, message as decode};
    use axum::{Router, body::Bytes, http::HeaderMap, routing::post};

    fn event() -> Value {
        json!({"id":"400","channel_id":"300","type":0,"content":"","author":{"id":"200"},
            "attachments":[{"id":"800","filename":"image.png","size":4,
                "url":"https://cdn.discordapp.com/attachments/300/800/image.png?ex=fake&hm=fake"}]})
    }

    #[tokio::test]
    async fn gateway_attachment_only_and_cdn_fetch_are_scoped() {
        let msg = decode(&event(), "100", Scope::DirectMessages).unwrap();
        assert_eq!(msg.attachment().unwrap().filename, "image.png");
        assert_eq!(msg.text(), "");
        let wrong = Discord::new("fixture.token", "101").unwrap();
        assert!(matches!(
            wrong.receive_attachment(&msg).await,
            Err(Error::WrongDestination)
        ));
        let mut invalid = event();
        invalid["attachments"][0]["url"] =
            json!("https://example.com/attachments/300/800/image.png");
        assert!(decode(&invalid, "100", Scope::DirectMessages).is_none());
        let (url, requests) = crate::test_support::server(vec![(200, "", "data".into())]);
        let mut handle = DiscordAttachment::parse(&event()["attachments"][0]).unwrap();
        // Override only inside the fixture; parse never accepts loopback.
        handle.url = Url::parse(&format!("{url}/fixture-image.png")).unwrap();
        let mut incoming = msg;
        if let Destination::Discord { attachment, .. } = incoming.destination.as_mut() {
            *attachment = Some(handle);
        }
        let bot = Discord::new("fixture.token", "100").unwrap();
        let file = bot.receive_attachment(&incoming).await.unwrap().unwrap();
        assert_eq!(file.filename(), "image.png");
        assert_eq!(file.bytes(), b"data");
        let call = requests.recv().unwrap();
        assert!(call.request.starts_with("GET /fixture-image.png "));
        assert!(
            !call
                .headers
                .iter()
                .any(|value| value.to_ascii_lowercase().starts_with("authorization:"))
        );
    }

    #[tokio::test]
    async fn attachment_reply_uses_native_upload_and_original_thread() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/channels/300/messages",
            post(|headers: HeaderMap, body: Bytes| async move {
                assert_eq!(headers[header::AUTHORIZATION], "Bot fixture.token");
                assert!(
                    headers[header::CONTENT_TYPE]
                        .to_str()
                        .unwrap()
                        .starts_with("multipart/form-data; boundary=")
                );
                let body = std::str::from_utf8(&body).unwrap();
                assert!(body.contains("name=\"files[0]\"; filename=\"report.txt\""));
                assert!(body.contains("\r\n\r\nartifact bytes\r\n"));
                let payload_json = body
                    .split("name=\"payload_json\"")
                    .nth(1)
                    .unwrap()
                    .split("\r\n\r\n")
                    .nth(1)
                    .unwrap()
                    .lines()
                    .next()
                    .unwrap();
                let payload: Value = serde_json::from_str(payload_json).unwrap();
                assert_eq!(
                    payload["attachments"],
                    json!([{"id":0,"filename":"report.txt"}])
                );
                assert_eq!(
                    payload["message_reference"],
                    json!({"message_id":"400","channel_id":"300","fail_if_not_exists":true})
                );
                assert_eq!(
                    payload["allowed_mentions"],
                    json!({"parse":[],"replied_user":false})
                );
                assert!(payload.get("content").is_none());
                axum::Json(json!({"id":"500","channel_id":"300"}))
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut bot = Discord::new("fixture.token", "100").unwrap();
        bot.api = api;
        let msg = decode(&event(), "100", Scope::DirectMessages).unwrap();
        let file = Attachment::new("report.txt", b"artifact bytes".to_vec()).unwrap();
        assert_eq!(
            bot.reply_with_attachment(&msg, "", &file)
                .await
                .unwrap()
                .message_id,
            "500"
        );
        server.abort();
    }
}
