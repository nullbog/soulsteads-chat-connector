//! Matrix HTTP fixture derived from the Shell Activity Parity checks listed in
//! docs/testing/connector-migration.md. Included by matrix.rs in test builds.

use super::Matrix;
use crate::{
    Chat,
    format::{ToolPreview, ToolStatus},
};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
const OUTPUT: &str = "FIXTURE_STDOUT\nFIXTURE_STDERR";
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::Mutex, time::timeout};

const ROOM: &str = "!fixture:localhost";
const TOKEN: &str = "fixture-token";
type Posts = Arc<Mutex<Vec<(String, Value)>>>;

async fn homeserver(State(posts): State<Posts>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    if request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        != Some("Bearer fixture-token")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match (request.method(), path.as_str()) {
        (&Method::GET, "/proxy/_matrix/client/v3/account/whoami") =>
            Json(json!({"user_id":"@bot:localhost"})).into_response(),
        (&Method::GET, "/proxy/_matrix/client/v3/sync") =>
            Json(json!({"next_batch":"second","rooms":{"join":{(ROOM):{"timeline":{"events":[
                {"type":"m.room.message","event_id":"$trigger","sender":"@human:localhost",
                 "content":{"msgtype":"m.text","body":"run fixture","m.relates_to":{"rel_type":"m.thread","event_id":"$root"}}}
            ]}}}}})).into_response(),
        (&Method::GET, "/proxy/_matrix/client/v3/rooms/!fixture:localhost/state") =>
            Json(json!([])).into_response(),
        (&Method::PUT, _) if path.starts_with("/proxy/_matrix/client/v3/rooms/!fixture:localhost/send/m.room.message/") => {
            let bytes = axum::body::to_bytes(request.into_body(), 16_384).await.unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            let mut posts = posts.lock().await;
            posts.push((path, body));
            Json(json!({"event_id":format!("$fixture-{}", posts.len())})).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[tokio::test]
async fn output_only_tool_notice_stays_in_the_original_thread_and_never_exposes_command() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}/proxy", listener.local_addr().unwrap());
        let posts = Posts::default();
        let app = Router::new()
            .fallback(any(homeserver))
            .with_state(posts.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let matrix = Matrix::connect(&base, TOKEN, [ROOM.into()]).await.unwrap();
        let inbound = matrix.sync(Some("first")).await.unwrap();
        let [event] = inbound.messages.as_slice() else {
            panic!("expected one normalized inbound message");
        };
        let chat: &dyn Chat = &matrix;
        assert_eq!(
            chat.show_tool(
                event,
                "exec_command",
                ToolStatus::Completed,
                ToolPreview {
                    command: None,
                    output: Some(OUTPUT),
                    ..ToolPreview::default()
                }
            )
            .await
            .unwrap()
            .message_id,
            "$fixture-1"
        );
        assert_eq!(
            chat.respond(event, "Final fixture answer")
                .await
                .unwrap()
                .message_id,
            "$fixture-2"
        );

        let sent = posts.lock().await;
        assert_eq!(sent.len(), 2);
        assert_ne!(
            sent[0].0, sent[1].0,
            "notice and final reply use different transactions"
        );
        for (_, body) in sent.iter() {
            assert_eq!(body["m.relates_to"]["event_id"], "$root");
            assert_eq!(body["m.relates_to"]["rel_type"], "m.thread");
            assert_eq!(body["m.relates_to"]["is_falling_back"], false);
            assert_eq!(
                body["m.relates_to"]["m.in_reply_to"]["event_id"],
                "$trigger"
            );
            assert_eq!(body["m.mentions"], json!({"user_ids":[],"room":false}));
        }
        let notice = &sent[0].1;
        assert_eq!(notice["format"], "org.matrix.custom.html");
        assert!(
            notice["formatted_body"]
                .as_str()
                .unwrap()
                .contains("<pre><code>FIXTURE_STDOUT\nFIXTURE_STDERR</code></pre>")
        );
        assert!(notice["body"].as_str().unwrap().contains(OUTPUT));
        assert!(!notice.to_string().contains("BUILD_OK"));
        assert!(!notice.to_string().contains("Command"));
        assert_eq!(sent[1].1["body"], "Final fixture answer");
        server.abort();
    })
    .await
    .unwrap();
}
