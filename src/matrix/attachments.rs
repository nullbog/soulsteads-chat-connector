//! Native Matrix media without direct requests to event-provided origins.
use super::*;
use crate::{Attachment, AttachmentChat, AttachmentFuture, AttachmentInfo, MAX_ATTACHMENT_BYTES};

#[derive(Clone, Debug)]
pub(crate) struct MatrixAttachment {
    server: String,
    media: String,
    info: AttachmentInfo,
}

impl MatrixAttachment {
    pub(super) fn parse(content: &Value) -> Option<Self> {
        if !content["file"].is_null() {
            return None; // Encrypted attachments are outside this connector.
        }
        let (server, media) = mxc(content["url"].as_str()?)?;
        let filename = content["filename"]
            .as_str()
            .or_else(|| content["body"].as_str())?;
        let filename = if filename.is_empty() || filename.len() > 255 {
            "attachment".into()
        } else {
            filename.into()
        };
        Some(Self {
            server: server.into(),
            media: media.into(),
            info: AttachmentInfo {
                filename,
                size: content["info"]["size"]
                    .as_u64()
                    .map_or(0, |size| usize::try_from(size).unwrap_or(usize::MAX)),
            },
        })
    }

    pub(crate) fn info(&self) -> AttachmentInfo {
        self.info.clone()
    }
}

// The serverName and mediaId are path segments on the configured homeserver,
// never an authority used for the request. Bound both before retaining them.
fn mxc(value: &str) -> Option<(&str, &str)> {
    let (server, media) = value.strip_prefix("mxc://")?.split_once('/')?;
    if !server
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'[')
        || server.len() > 255
        || media.is_empty()
        || media.len() > 255
        || !server
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'))
        || !media
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    Some((server, media))
}

fn media_endpoint(base: &Url, segments: &[&str]) -> Result<Url, Error> {
    let mut url = base.clone();
    url.path_segments_mut()
        .map_err(|_| Error::Configuration)?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

impl AttachmentChat for Matrix {
    fn receive_attachment<'a>(
        &'a self,
        message: &'a Message,
    ) -> AttachmentFuture<'a, Option<Attachment>> {
        Box::pin(async move {
            let (room, attachment) = match message.destination.as_ref() {
                Destination::Matrix {
                    connector,
                    room,
                    attachment,
                    ..
                } if Arc::ptr_eq(connector, &self.connector) => (room, attachment),
                _ => return Err(Error::WrongDestination),
            };
            let Some(attachment) = attachment else {
                return Ok(None);
            };
            if attachment.info.size > MAX_ATTACHMENT_BYTES {
                return Err(Error::AttachmentLimit);
            }
            if self.encrypted(room).await? {
                return Err(Error::ProviderRejected);
            }
            let url = media_endpoint(
                &self.base,
                &[
                    "_matrix",
                    "client",
                    "v1",
                    "media",
                    "download",
                    &attachment.server,
                    &attachment.media,
                ],
            )?;
            let mut response = http::checked(
                self.client
                    .get(url)
                    .header(reqwest::header::AUTHORIZATION, self.authorization.clone()),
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
            Attachment::new(attachment.info.filename.clone(), bytes).map(Some)
        })
    }

    fn reply_with_attachment<'a>(
        &'a self,
        to: &'a Message,
        text: &'a str,
        attachment: &'a Attachment,
    ) -> AttachmentFuture<'a, Receipt> {
        Box::pin(async move {
            let (room, event, thread) = match to.destination.as_ref() {
                Destination::Matrix {
                    connector,
                    room,
                    event,
                    thread,
                    ..
                } if Arc::ptr_eq(connector, &self.connector) => (room, event, thread),
                _ => return Err(Error::WrongDestination),
            };
            if !text.is_empty() {
                check_text(text, 4000)?;
            }
            if self.encrypted(room).await? {
                return Err(Error::ProviderRejected);
            }
            let result = http::body_json(
                self.client
                    .post(media_endpoint(
                        &self.base,
                        &["_matrix", "media", "v3", "upload"],
                    )?)
                    .query(&[("filename", attachment.filename())])
                    .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
                    .header(reqwest::header::CONTENT_TYPE, attachment.content_type())
                    .body(attachment.bytes().to_vec()),
            )
            .await?;
            let uri = result["content_uri"]
                .as_str()
                .filter(|uri| mxc(uri).is_some())
                .ok_or(Error::Payload)?;
            let mut relation = json!({"m.in_reply_to":{"event_id":event}});
            if let Some(root) = thread {
                relation["rel_type"] = json!("m.thread");
                relation["event_id"] = json!(root);
                relation["is_falling_back"] = json!(false);
            }
            let body = json!({
                "msgtype": if attachment.image_mime().is_some() { "m.image" } else { "m.file" },
                "body": if text.is_empty() { attachment.filename() } else { text },
                "filename": attachment.filename(),
                "url": uri,
                "info": { "size": attachment.bytes().len(), "mimetype": attachment.content_type() },
                "m.relates_to": relation,
                "m.mentions":{"user_ids":[],"room":false}
            });
            // Upload and event delivery are separate operations; fail closed
            // if the room became encrypted while the upload was in flight.
            if self.encrypted(room).await? {
                return Err(Error::ProviderRejected);
            }
            let transaction = uuid::Uuid::new_v4().to_string();
            let result = http::body_json(
                self.client
                    .put(endpoint(
                        &self.base,
                        &["rooms", room, "send", "m.room.message", &transaction],
                    )?)
                    .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
                    .json(&body),
            )
            .await?;
            Ok(Receipt {
                message_id: id(&result["event_id"], '$').ok_or(Error::Payload)?.into(),
            })
        })
    }
}
