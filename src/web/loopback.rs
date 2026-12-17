use super::{Snapshot, WebChat};
use crate::{Attachment, Error, MAX_ATTACHMENT_BYTES};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::net::SocketAddr;

#[derive(Clone)]
struct Guard {
    authority: String,
    origin: String,
}

impl WebChat {
    /// A runnable single-conversation browser demo. Serve on the same
    /// loopback address supplied here, without a proxy or reverse tunnel.
    /// There is no login; any local process that can reach this port can use
    /// it. Use your own authenticated router around submit/snapshot instead
    /// for any shared machine or remote deployment.
    pub fn loopback_router(&self, bound: SocketAddr) -> Result<Router, Error> {
        if !bound.ip().is_loopback() || bound.port() == 0 {
            return Err(Error::Configuration);
        }
        let authority = bound.to_string();
        let guard = Guard {
            origin: format!("http://{authority}"),
            authority,
        };
        Ok(Router::new()
            .route("/", get(index))
            .route("/app.js", get(script))
            .route("/style.css", get(style))
            .route(
                "/api/messages",
                post(submit).layer(DefaultBodyLimit::max(25 * 1024)),
            )
            .route(
                "/api/uploads",
                post(upload).layer(DefaultBodyLimit::max(MAX_ATTACHMENT_BYTES + 25 * 1024)),
            )
            .route("/api/attachments/{row_id}", get(download))
            .route("/api/events", get(events))
            .with_state(self.clone())
            .layer(middleware::from_fn_with_state(guard, guard_request)))
    }
}

fn exactly_one(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let all = headers.get_all(name);
    let mut entries = all.iter();
    let value = entries.next()?.to_str().ok()?;
    entries.next().is_none().then_some(value)
}

async fn guard_request(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    // The demo is deliberately bound to the exact numerical loopback
    // authority. Reject arbitrary Host values instead of trusting DNS.
    let host_matches = exactly_one(headers, header::HOST) == Some(guard.authority.as_str());
    let write = request.method() != Method::GET && request.method() != Method::HEAD;
    let origin_allowed = if write || headers.contains_key(header::ORIGIN) {
        exactly_one(headers, header::ORIGIN) == Some(guard.origin.as_str())
    } else {
        true
    };
    let mut response = if host_matches && origin_allowed {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self';              form-action 'none'; base-uri 'none'; frame-ancestors 'none'",
        ),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn index() -> Html<&'static str> {
    Html(include_str!("index.html"))
}

async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("app.js"),
    )
}

async fn style() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("style.css"),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    text: String,
}

#[derive(Serialize)]
struct Accepted {
    message_id: String,
}

async fn submit(State(chat): State<WebChat>, Json(input): Json<Input>) -> Response {
    submit_result(chat.submit("local-owner", &input.text))
}

async fn upload(State(chat): State<WebChat>, multipart: Multipart) -> Response {
    match tokio::time::timeout(std::time::Duration::from_secs(10), read_upload(multipart)).await {
        Ok(Ok((text, file))) => {
            submit_result(chat.submit_with_attachment("local-owner", &text, file))
        }
        Ok(Err(status)) => status.into_response(),
        Err(_) => StatusCode::REQUEST_TIMEOUT.into_response(),
    }
}

async fn read_upload(mut multipart: Multipart) -> Result<(String, Attachment), StatusCode> {
    let mut text = None;
    let mut file = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| error.status())?
    {
        match field.name() {
            Some("text") if text.is_none() && field.file_name().is_none() => {
                let bytes = field.bytes().await.map_err(|error| error.status())?;
                if bytes.len() > 4096 * 4 {
                    return Err(StatusCode::UNPROCESSABLE_ENTITY);
                }
                text =
                    Some(String::from_utf8(bytes.to_vec()).map_err(|_| StatusCode::BAD_REQUEST)?);
            }
            Some("file") if file.is_none() => {
                let filename = field.file_name().ok_or(StatusCode::BAD_REQUEST)?.to_owned();
                let bytes = field.bytes().await.map_err(|error| error.status())?;
                if bytes.len() > MAX_ATTACHMENT_BYTES {
                    return Err(StatusCode::PAYLOAD_TOO_LARGE);
                }
                file = Some(
                    Attachment::new(filename, bytes.to_vec())
                        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?,
                );
            }
            _ => return Err(StatusCode::BAD_REQUEST),
        }
    }
    Ok((
        text.unwrap_or_default(),
        file.ok_or(StatusCode::BAD_REQUEST)?,
    ))
}

async fn download(State(chat): State<WebChat>, Path(row_id): Path<u64>) -> Response {
    let file = match chat.retained_attachment(row_id) {
        Ok(Some(file)) => file,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    // Always download as uninterpreted bytes. Encode the original label in
    // RFC 5987 syntax rather than interpolating it into a quoted header.
    let mut disposition = String::from("attachment; filename=\"download\"; filename*=UTF-8''");
    for byte in file.filename().bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            disposition.push(char::from(byte));
        } else {
            let _ = write!(disposition, "%{byte:02X}");
        }
    }
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, disposition.as_str()),
        ],
        file.bytes().to_vec(),
    )
        .into_response()
}

fn submit_result(result: Result<String, Error>) -> Response {
    match result {
        Ok(message_id) => (StatusCode::ACCEPTED, Json(Accepted { message_id })).into_response(),
        Err(Error::TextLimit) => {
            (StatusCode::UNPROCESSABLE_ENTITY, "Enter 1–4096 characters.").into_response()
        }
        Err(Error::GatewayBackpressure | Error::Transport) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Chat is busy or unavailable. Nothing was queued.",
        )
            .into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    #[serde(default)]
    after: u64,
}

async fn events(
    State(chat): State<WebChat>,
    Query(cursor): Query<Cursor>,
) -> Result<Json<Snapshot>, StatusCode> {
    chat.snapshot_after(cursor.after)
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
