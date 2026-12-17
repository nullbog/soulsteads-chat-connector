use super::{Snapshot, WebChat};
use crate::Error;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Query, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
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
            .route("/api/messages", post(submit))
            .route("/api/events", get(events))
            .layer(DefaultBodyLimit::max(25 * 1024))
            .with_state(self.clone())
            .layer(middleware::from_fn_with_state(guard, guard_request)))
    }
}

fn exactly_one<'a>(headers: &'a HeaderMap, name: HeaderName) -> Option<&'a str> {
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
    match chat.submit("local-owner", &input.text) {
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
