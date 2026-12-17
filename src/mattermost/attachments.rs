//! Authenticated native uploads, downloads, and exact-thread file replies.
use super::*;
use crate::{Attachment, AttachmentChat, AttachmentFuture, AttachmentInfo, MAX_ATTACHMENT_BYTES};

#[derive(Clone, Debug)]
pub(crate) struct MattermostAttachment {
    file_id: String,
    info: AttachmentInfo,
}

impl MattermostAttachment {
    pub(super) fn parse(post: &Value) -> Option<Self> {
        let file_id = id(post["file_ids"].as_array()?.first()?)?;
        let metadata = post["metadata"]["files"]
            .as_array()
            .and_then(|files| files.iter().find(|entry| id(&entry["id"]) == Some(file_id)));
        let filename = metadata
            .and_then(|entry| entry["name"].as_str())
            .filter(|name| !name.is_empty() && name.len() <= 255)
            .unwrap_or("attachment");
        let size = metadata
            .and_then(|entry| entry["size"].as_u64())
            .map_or(0, |size| usize::try_from(size).unwrap_or(usize::MAX));
        Some(Self {
            file_id: file_id.into(),
            info: AttachmentInfo {
                filename: filename.into(),
                size,
            },
        })
    }

    pub(crate) fn info(&self) -> AttachmentInfo {
        self.info.clone()
    }
}

impl AttachmentChat for Mattermost {
    fn receive_attachment<'a>(
        &'a self,
        message: &'a Message,
    ) -> AttachmentFuture<'a, Option<Attachment>> {
        Box::pin(async move {
            let attachment = match message.destination.as_ref() {
                Destination::Mattermost {
                    origin,
                    bot,
                    attachment,
                    ..
                } if origin == self.api.as_str() && bot == &self.bot_id => attachment,
                _ => return Err(Error::WrongDestination),
            };
            let Some(attachment) = attachment else {
                return Ok(None);
            };
            if attachment.info.size > MAX_ATTACHMENT_BYTES {
                return Err(Error::AttachmentLimit);
            }
            // WebSocket posts may omit metadata; resolve it only after
            // the caller admits the message. Do not accept a public file URL.
            let file = attachment.file_id.as_str();
            let metadata = http::body_json(
                self.client
                    .get(self.endpoint(&["files", file, "info"]))
                    .header(reqwest::header::AUTHORIZATION, self.auth.clone()),
            )
            .await?;
            if id(&metadata["id"]) != Some(file)
                || id(&metadata["post_id"]) != Some(message.event_id())
            {
                return Err(Error::WrongDestination);
            }
            let filename = metadata["name"].as_str().ok_or(Error::Payload)?;
            if metadata["size"]
                .as_u64()
                .is_some_and(|size| size > MAX_ATTACHMENT_BYTES as u64)
            {
                return Err(Error::AttachmentLimit);
            }
            let mut response = http::checked(
                self.client
                    .get(self.endpoint(&["files", file]))
                    .header(reqwest::header::AUTHORIZATION, self.auth.clone()),
            )
            .await?;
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
            Attachment::new(filename, bytes).map(Some)
        })
    }

    fn reply_with_attachment<'a>(
        &'a self,
        to: &'a Message,
        text: &'a str,
        attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(self.send_file(to, text, attachment, false))
    }

    fn reply_with_attachment_in_context<'a>(
        &'a self,
        to: &'a Message,
        text: &'a str,
        attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(self.send_file(
            to,
            text,
            attachment,
            to.context() == crate::ChatContext::Main,
        ))
    }
}

impl Mattermost {
    async fn send_file(
        &self,
        to: &Message,
        text: &str,
        attachment: &Attachment,
        top_level: bool,
    ) -> Result<Receipt, Error> {
        let (channel, root) = match to.destination.as_ref() {
            Destination::Mattermost {
                origin,
                bot,
                channel,
                root,
                ..
            } if origin == self.api.as_str() && bot == &self.bot_id => (channel, root),
            _ => return Err(Error::WrongDestination),
        };
        let root = if top_level { "" } else { root };
        let text = text.replace('@', "@\u{200b}");
        if !text.is_empty() {
            check_text(&text, REPLY_LIMIT)?;
        }
        // Mattermost >= 4.8 accepts binary upload with these query
        // parameters. Upload first, then create the exact-thread post.
        let result = http::body_json(
            self.client
                .post(self.endpoint(&["files"]))
                .query(&[
                    ("channel_id", channel.as_str()),
                    ("filename", attachment.filename()),
                ])
                .header(reqwest::header::AUTHORIZATION, self.auth.clone())
                .header(reqwest::header::CONTENT_TYPE, attachment.content_type())
                .body(attachment.bytes().to_vec()),
        )
        .await?;
        let file = result["file_infos"]
            .as_array()
            .filter(|items| items.len() == 1)
            .and_then(|items| id(&items[0]["id"]))
            .ok_or(Error::Payload)?;
        let result = http::body_json(
            self.client
                .post(self.endpoint(&["posts"]))
                .query(&[("silent", "true")])
                .header(reqwest::header::AUTHORIZATION, self.auth.clone())
                .json(&json!({
                    "channel_id": channel,
                    "root_id": root,
                    "message": text,
                    "file_ids": [file]
                })),
        )
        .await?;
        if id(&result["channel_id"]) != Some(channel) || result["root_id"].as_str() != Some(root) {
            return Err(Error::WrongDestination);
        }
        Ok(Receipt {
            message_id: id(&result["id"]).ok_or(Error::Payload)?.into(),
        })
    }
}
