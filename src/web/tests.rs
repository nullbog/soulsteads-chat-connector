use super::*;
use crate::{
    Chat,
    format::{ToolPreview, ToolStatus},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

#[tokio::test]
async fn isolates_conversations_and_limits_queued_input() {
    // Equal caller-facing conversation IDs do not grant access to a route.
    let (left, mut inbox) = WebChat::new("same").unwrap();
    let (right, _other_inbox) = WebChat::new("same").unwrap();
    for _ in 0..INBOX_LIMIT {
        left.submit("app-verified-user", "ping").unwrap();
    }
    assert_eq!(
        left.submit("app-verified-user", "extra"),
        Err(Error::GatewayBackpressure)
    );
    let snapshot = left.snapshot_after(0).unwrap();
    assert_eq!(snapshot.messages.len(), INBOX_LIMIT);
    let event = inbox.recv().await.unwrap();
    assert_eq!(event.provider(), Provider::Web);
    assert_eq!(event.sender_id(), "app-verified-user");
    assert_eq!(event.conversation_id(), "same");
    assert_eq!(
        right.respond(&event, "wrong session").await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        right.indicate_typing(&event).await,
        Err(Error::WrongDestination)
    );
    assert!(right.snapshot_after(0).unwrap().messages.is_empty());
    left.submit("app-verified-user", "inbox drained one")
        .unwrap();
    assert!(
        left.snapshot_after(snapshot.cursor)
            .unwrap()
            .messages
            .iter()
            .all(|row| row.text != "extra")
    );
}

#[tokio::test]
async fn bounded_history_reports_omissions_and_stale_cursor() {
    let (web, mut inbox) = WebChat::new("room").unwrap();
    for _ in 0..(RETAINED + 2) {
        web.submit("fixture", "ping").unwrap();
        inbox.recv().await.unwrap();
    }
    let page = web.snapshot_after(0).unwrap();
    assert!(page.gap);
    assert_eq!(page.messages.len(), RETAINED);
    let reset = web.snapshot_after(u64::MAX).unwrap();
    assert!(reset.gap);
    assert_eq!(reset.cursor, page.cursor);
    assert_eq!(reset.messages[0].id, page.messages[0].id);
}

async fn request(addr: std::net::SocketAddr, raw: &str) -> String {
    timeout(Duration::from_secs(5), async {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).await.unwrap();
        String::from_utf8(bytes).unwrap()
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn loopback_browser_signals_keep_tool_and_reply_content_safe() {
    let (chat, mut inbox) = WebChat::new("browser-fixture").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    assert!(
        chat.loopback_router("0.0.0.0:8789".parse().unwrap())
            .is_err()
    );
    let app = chat.loopback_router(addr).unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let root = request(
        addr,
        &format!("GET / HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(root.starts_with("HTTP/1.1 200"), "{root}");
    assert!(root.contains("content-security-policy: default-src 'none'"));
    assert!(root.contains("cache-control: no-store"));
    assert!(root.contains("src=\"/app.js\""));
    let app_js = request(
        addr,
        &format!("GET /app.js HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(app_js.contains("text/javascript"));
    let wrong_host = request(
        addr,
        "GET / HTTP/1.1\r\nHost: other.invalid\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(wrong_host.starts_with("HTTP/1.1 403"), "{wrong_host}");

    let body = r#"{"text":"<script>not markup</script>"}"#;
    let post = |origin: &str| {
        format!(
            "POST /api/messages HTTP/1.1\r\nHost: {addr}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    };
    let cross_origin = request(addr, &post("https://other.invalid")).await;
    assert!(cross_origin.starts_with("HTTP/1.1 403"));
    assert!(inbox.try_recv().is_err());
    let accepted = request(addr, &post(&format!("http://{addr}"))).await;
    assert!(accepted.starts_with("HTTP/1.1 202"), "{accepted}");
    let event = inbox.recv().await.unwrap();
    assert_eq!(event.sender_id(), "local-owner");
    assert_eq!(event.text(), "<script>not markup</script>");
    assert!(
        chat.snapshot_after(0).unwrap().messages[0]
            .formatted_html
            .is_none()
    );

    assert_eq!(chat.indicate_typing(&event).await, Ok(TypingOutcome::Sent));
    let typing = request(
        addr,
        &format!("GET /api/events?after=1 HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(typing.contains("\"typing\":true"), "{typing}");
    chat.show_tool(
        &event,
        "exec_command",
        ToolStatus::Completed,
        ToolPreview {
            command: Some("cargo test --locked"),
            ..ToolPreview::default()
        },
    )
    .await
    .unwrap();
    chat.respond(&event, "**Pong** with <span>literal markup</span>.")
        .await
        .unwrap();
    let output = chat.snapshot_after(1).unwrap();
    assert_eq!(output.messages.len(), 2);
    assert!(!output.typing);
    assert_eq!(
        output.messages[0].in_reply_to.as_deref(),
        Some(event.event_id())
    );
    assert!(output.messages[0].text.contains("cargo test --locked"));
    assert!(!output.messages[0].text.contains("Output"));
    let html = output.messages[1].formatted_html.as_deref().unwrap();
    assert!(html.contains("<b>Pong</b>"), "{html}");
    assert!(
        html.contains("&lt;span&gt;") && !html.contains("<span>"),
        "{html}"
    );
    server.abort();
}

#[tokio::test]
async fn edits_replace_a_tool_row_without_crossing_session_bindings() {
    use crate::{AgentEvent, ToolDisplay, ToolUpdate, Turn};
    let (web, mut inbox) = WebChat::new("room").unwrap();
    let (other, mut other_inbox) = WebChat::new("room").unwrap();
    web.submit("fixture", "ping").unwrap();
    other.submit("fixture", "ping").unwrap();
    let event = inbox.recv().await.unwrap();
    let other_event = other_inbox.recv().await.unwrap();
    // Both transcripts produce the same public event IDs and message IDs.
    let receipt = web.respond(&event, "original").await.unwrap();
    other.respond(&other_event, "independent").await.unwrap();
    let posted = PostedReply::new(&event, receipt);
    let formatted = crate::format::render(Provider::Web, "replacement");
    assert_eq!(
        other
            .edit_formatted(&other_event, &posted, &formatted)
            .await,
        Err(Error::WrongDestination)
    );

    let mut turn = Turn::new(&web, &event, ToolDisplay::default());
    let mut running = ToolUpdate::new("call", "exec_command", ToolStatus::Running);
    running.command = Some("cargo test --locked");
    turn.handle(AgentEvent::Tool(running)).await.unwrap();
    let first = web.snapshot_after(2).unwrap();
    assert_eq!(first.messages.len(), 1);
    let row_id = first.messages[0].id;
    let mut completed = ToolUpdate::new("call", "exec_command", ToolStatus::Completed);
    completed.output = Some("PRIVATE_STDOUT");
    turn.handle(AgentEvent::Tool(completed)).await.unwrap();
    let changed = web.snapshot_after(first.cursor).unwrap();
    assert_eq!(changed.messages.len(), 1);
    assert_eq!(changed.messages[0].id, row_id);
    assert!(changed.messages[0].text.contains("cargo test --locked"));
    assert!(!changed.messages[0].text.contains("PRIVATE_STDOUT"));
    assert_ne!(changed.messages[0].text, first.messages[0].text);
    turn.handle(AgentEvent::Final("**Done**")).await.unwrap();
    let final_page = web.snapshot_after(changed.cursor).unwrap();
    assert_eq!(final_page.messages.len(), 1);
    assert!(final_page.messages[0].id > row_id);
    assert!(other.snapshot_after(2).unwrap().messages.is_empty());
    assert_eq!(web.snapshot_after(0).unwrap().messages.len(), 4);
}

#[tokio::test]
async fn agent_deltas_and_final_use_one_browser_reply() {
    use crate::{AgentEvent, ToolDisplay, Turn, TurnDelivery};
    let (web, mut inbox) = WebChat::new("streaming").unwrap();
    web.submit("owner", "hello").unwrap();
    let input = inbox.recv().await.unwrap();
    let mut turn = Turn::new(&web, &input, ToolDisplay::default());

    turn.handle(AgentEvent::TextDelta("**First**"))
        .await
        .unwrap();
    let first = web.snapshot_after(1).unwrap();
    assert_eq!(first.messages.len(), 1);
    let id = first.messages[0].id;
    assert_eq!(
        first.messages[0].formatted_html.as_deref(),
        Some("<b>First</b>")
    );

    turn.handle(AgentEvent::TextDelta(" second")).await.unwrap();
    let updated = web.snapshot_after(first.cursor).unwrap();
    assert_eq!(updated.messages.len(), 1);
    assert_eq!(updated.messages[0].id, id);
    assert_eq!(updated.messages[0].text, "First second");

    let result = turn.handle(AgentEvent::Final("**Done**")).await.unwrap();
    let TurnDelivery::Finished {
        reply: Some(receipt),
        activity_error: None,
    } = result
    else {
        panic!("expected final receipt");
    };
    assert_eq!(receipt.message_id, id.to_string());
    let full = web.snapshot_after(0).unwrap();
    assert_eq!(full.messages.len(), 2);
    assert_eq!(full.messages[1].id, id);
    assert_eq!(
        full.messages[1].formatted_html.as_deref(),
        Some("<b>Done</b>")
    );
}

#[tokio::test]
async fn attachment_round_trip_and_early_eviction_are_bound_to_the_web_instance() {
    let (chat, mut inbox) = WebChat::new("room").unwrap();
    let (other, _inbox) = WebChat::new("room").unwrap();
    let sent = Attachment::new("build report.bin", vec![0, 127, 128, 255]).unwrap();
    let id = chat
        .submit_with_attachment("fixture", "", sent.clone())
        .unwrap();
    let event = inbox.recv().await.unwrap();
    assert!(event.text().is_empty());
    assert_eq!(event.attachment().unwrap().filename, "build report.bin");
    assert_eq!(
        chat.receive_attachment(&event)
            .await
            .unwrap()
            .unwrap()
            .bytes(),
        sent.bytes()
    );
    assert!(matches!(
        other.receive_attachment(&event).await,
        Err(Error::WrongDestination)
    ));
    assert_eq!(
        other.reply_with_attachment(&event, "", &sent).await,
        Err(Error::WrongDestination)
    );
    let reply = chat.reply_with_attachment(&event, "", &sent).await.unwrap();
    let id = id.parse().unwrap();
    let reply_id = reply.message_id.parse().unwrap();
    assert!(other.retained_attachment(id).unwrap().is_none());
    let snapshot = chat.snapshot_after(0).unwrap();
    assert_eq!(snapshot.messages.len(), 2);
    assert_eq!(snapshot.messages[1].attachment.as_ref().unwrap().size, 4);
    assert_eq!(
        chat.retained_attachment(reply_id).unwrap().unwrap().bytes(),
        sent.bytes()
    );
    let large = Attachment::new("full.bin", vec![42; crate::MAX_ATTACHMENT_BYTES]).unwrap();
    for _ in 0..(RETAINED_ATTACHMENT_BYTES / crate::MAX_ATTACHMENT_BYTES) {
        chat.reply_with_attachment(&event, "", &large)
            .await
            .unwrap();
    }
    let page = chat.snapshot_after(snapshot.cursor).unwrap();
    assert!(page.gap);
    assert_eq!(
        page.messages.len(),
        RETAINED_ATTACHMENT_BYTES / crate::MAX_ATTACHMENT_BYTES
    );
    assert!(chat.retained_attachment(id).unwrap().is_none());
    assert!(chat.retained_attachment(reply_id).unwrap().is_none());
}

#[tokio::test]
async fn multipart_upload_and_download_keep_binary_bytes_off_the_transcript() {
    let (chat, mut inbox) = WebChat::new("room").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = chat.loopback_router(addr).unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let boundary = "fixture-boundary";
    let encoded = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\noptional caption\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"report & notes.bin\"\r\nContent-Type: application/octet-stream\r\n\r\nfixture bytes\r\n--{boundary}--\r\n"
    );
    let submitted = request(
        addr,
        &format!(
            "POST /api/uploads HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nConnection: close\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\n\r\n{encoded}",
            encoded.len()
        ),
    )
    .await;
    assert!(submitted.starts_with("HTTP/1.1 202"), "{submitted}");
    let event = inbox.recv().await.unwrap();
    assert_eq!(event.text(), "optional caption");
    assert_eq!(
        chat.receive_attachment(&event)
            .await
            .unwrap()
            .unwrap()
            .bytes(),
        b"fixture bytes"
    );
    let received = request(
        addr,
        &format!(
            "GET /api/attachments/{} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n",
            event.event_id()
        ),
    )
    .await;
    assert!(received.starts_with("HTTP/1.1 200"), "{received}");
    assert!(received.contains("content-type: application/octet-stream"));
    assert!(received.contains("filename*=UTF-8''report%20%26%20notes.bin"));
    assert!(received.ends_with("\r\n\r\nfixture bytes"));
    let snapshot = request(
        addr,
        &format!("GET /api/events HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(snapshot.contains("report & notes.bin"));
    assert!(!snapshot.contains("fixture bytes"));
    server.abort();
}
