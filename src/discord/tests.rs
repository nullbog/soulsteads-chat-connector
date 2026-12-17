use super::*;
use crate::test_support::server;
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;

fn event(mid: &str, guild: bool) -> Value {
    let mut event = json!({
        "id":mid,"type":0,"channel_id":"300","content":"ping",
        "author":{"id":"200","bot":false}
    });
    if guild {
        event["guild_id"] = json!("900");
    }
    event
}

#[test]
fn ignores_unroutable_and_nonhuman_events() {
    let sample = event("400", false);
    assert!(message(&sample, "100", Scope::DirectMessages).is_some());
    assert!(message(&event("400", true), "100", Scope::DirectMessages).is_none());
    assert!(message(&sample, "200", Scope::DirectMessages).is_none());
    for (pointer, value) in [
        ("/author/bot", json!(true)),
        ("/content", json!(" ")),
        ("/channel_id", json!("300/other")),
        ("/type", json!(7)),
    ] {
        let mut invalid = sample.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        assert!(message(&invalid, "100", Scope::DirectMessages).is_none());
    }
    let mut webhook = sample;
    webhook["webhook_id"] = json!("501");
    assert!(message(&webhook, "100", Scope::DirectMessages).is_none());
}

#[tokio::test]
async fn live_gateway_to_one_exact_rest_reply() {
    let (api, request) = server(vec![(201, "", json!({"id":"500"}).to_string())]);
    let mut discord = Discord::new("mock.bot.token", "100").unwrap();
    discord.api = api;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (heartbeat, acknowledged) = tokio::sync::oneshot::channel();
    let gateway = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut peer = accept_async(tcp).await.unwrap();
        peer.send(Frame::Text(
            json!({"op":10,"d":{"heartbeat_interval":1500}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let identify: Value =
            serde_json::from_str(peer.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(identify["op"], 2);
        assert_eq!(identify["d"]["token"], "mock.bot.token");
        assert_eq!(
            identify["d"]["intents"],
            DIRECT_MESSAGES | GUILD_MESSAGES | MESSAGE_CONTENT
        );
        let mut robot = event("398", true);
        robot["author"]["bot"] = json!(true);
        for packet in [
            json!({"op":0,"s":1,"t":"MESSAGE_CREATE","d":event("397",true)}),
            json!({"op":0,"s":2,"t":"READY","d":{"user":{"id":"100"}}}),
            json!({"op":0,"s":3,"t":"MESSAGE_CREATE","d":robot}),
            json!({"op":0,"s":4,"t":"MESSAGE_CREATE","d":event("400",true)}),
            json!({"op":1,"d":null}),
        ] {
            peer.send(Frame::Text(packet.to_string().into()))
                .await
                .unwrap();
        }
        loop {
            let frame = peer.next().await.unwrap().unwrap();
            let packet: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert_eq!(packet["op"], 1);
            peer.send(Frame::Text(json!({"op":11}).to_string().into()))
                .await
                .unwrap();
            if packet["d"] == 4 {
                break;
            }
        }
        heartbeat.send(()).unwrap();
        let _ = peer.next().await;
    });
    let mut connection = discord
        .connect_to(&url, Scope::DirectAndGuildMessages)
        .await
        .unwrap();
    let msg = tokio::time::timeout(Duration::from_secs(5), connection.next_message())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(msg.provider(), Provider::Discord);
    assert_eq!(msg.event_id(), "400");
    assert_eq!(msg.conversation_id(), "300"); // thread channel, not its parent
    assert_eq!(msg.sender_id(), "200");
    assert_eq!(msg.text(), "ping");
    assert_eq!(
        discord
            .reply(&msg, "@everyone pong https://example.com")
            .await
            .unwrap()
            .message_id,
        "500"
    );
    assert_eq!(
        Discord::new("other.token", "101")
            .unwrap()
            .reply(&msg, "no")
            .await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        discord.reply(&msg, &"😀".repeat(1001)).await,
        Err(Error::TextLimit)
    );
    tokio::time::timeout(Duration::from_secs(5), acknowledged)
        .await
        .unwrap()
        .unwrap();
    let sent = request.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(sent.request.starts_with("POST /channels/300/messages "));
    assert!(
        sent.headers
            .iter()
            .any(|line| line.eq_ignore_ascii_case("authorization: Bot mock.bot.token"))
    );
    assert_eq!(sent.body["content"], "@everyone pong https://example.com");
    assert_eq!(
        sent.body["allowed_mentions"],
        json!({"parse":[],"replied_user":false})
    );
    assert_eq!(sent.body["flags"], 4);
    assert_eq!(
        sent.body["message_reference"],
        json!({
            "message_id":"400","channel_id":"300","fail_if_not_exists":true
        })
    );
    drop(connection);
    tokio::time::timeout(Duration::from_secs(5), gateway)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn missing_ack_and_wrong_identity_terminate_connection() {
    for ready_id in ["101", "100"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let peer = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut peer = accept_async(tcp).await.unwrap();
            peer.send(Frame::Text(
                json!({"op":10,"d":{"heartbeat_interval":200}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            let _ = peer.next().await;
            peer.send(Frame::Text(
                json!({"op":0,"s":1,"t":"READY","d":{"user":{"id":ready_id}}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            while peer.next().await.is_some_and(|frame| frame.is_ok()) {}
        });
        let discord = Discord::new("mock.bot.token", "100").unwrap();
        let mut connection = discord
            .connect_to(&url, Scope::DirectMessages)
            .await
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), connection.next_message())
            .await
            .unwrap();
        assert_eq!(
            result.unwrap_err(),
            if ready_id == "100" {
                Error::GatewayTimeout
            } else {
                Error::Authentication
            }
        );
        drop(connection);
        tokio::time::timeout(Duration::from_secs(5), peer)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn rejected_reply_never_falls_back_or_retries() {
    let event = message(&event("400", false), "100", Scope::DirectMessages).unwrap();
    for (status, header, expected) in [
        (404, "", Error::Rejected(404)),
        (
            429,
            "Retry-After: 1.25\r\n",
            Error::RateLimited {
                retry_after_seconds: Some(2),
            },
        ),
    ] {
        let (api, request) = server(vec![(status, header, "{}".into())]);
        let mut connector = Discord::new("mock.bot.token", "100").unwrap();
        connector.api = api;
        assert_eq!(connector.reply(&event, "pong").await.unwrap_err(), expected);
        assert!(request.recv_timeout(Duration::from_secs(1)).is_ok());
        assert!(request.try_recv().is_err());
    }
}

#[tokio::test]
async fn full_queue_is_reported_without_dropping_old_messages() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut peer = accept_async(tcp).await.unwrap();
        peer.send(Frame::Text(
            json!({"op":10,"d":{"heartbeat_interval":15000}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let _ = peer.next().await;
        peer.send(Frame::Text(
            json!({"op":0,"s":1,"t":"READY","d":{"user":{"id":"100"}}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        for n in 0..=QUEUE_CAPACITY {
            peer.send(Frame::Text(
                json!({"op":0,"s":n+2,"t":"MESSAGE_CREATE","d":event(&(n+400).to_string(), false)})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        }
    });
    let discord = Discord::new("mock.bot.token", "100").unwrap();
    let mut connection = discord
        .connect_to(&url, Scope::DirectMessages)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        peer.await.unwrap();
        while !connection.driver.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        for n in 0..QUEUE_CAPACITY {
            assert_eq!(
                connection.next_message().await.unwrap().event_id(),
                (n + 400).to_string()
            );
        }
        assert_eq!(
            connection.next_message().await.unwrap_err(),
            Error::GatewayBackpressure
        );
    })
    .await
    .unwrap();
}
