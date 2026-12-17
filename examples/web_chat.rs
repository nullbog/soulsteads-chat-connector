use soulsteads_chat::{AgentEvent, ToolDisplay, Turn, web::WebChat};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = std::env::var("WEB_CHAT_PORT")
        .map(|value| value.parse::<u16>())
        .unwrap_or(Ok(8789))?;
    let listener =
        tokio::net::TcpListener::bind(std::net::SocketAddr::from(([127, 0, 0, 1], port))).await?;
    let address = listener.local_addr()?;
    let (chat, mut inbox) = WebChat::new("local-demo")?;
    let router = chat.loopback_router(address)?;

    // This fixture does not run any tools, call an agent, or access the network.
    tokio::spawn(async move {
        while let Some(message) = inbox.recv().await {
            let mut turn = Turn::new(&chat, &message, ToolDisplay::default());
            let _ = turn.handle(AgentEvent::Typing).await;
            tokio::time::sleep(std::time::Duration::from_millis(650)).await;
            let result = async {
                turn.handle(AgentEvent::TextDelta("**Pong.**")).await?;
                tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                turn.handle(AgentEvent::TextDelta(
                    " The local demo received your message.",
                ))
                .await?;
                turn.handle(AgentEvent::Final("")).await
            }
            .await;
            if let Err(error) = result {
                eprintln!("Could not add reply: {error}");
            }
        }
    });
    eprintln!("Open http://{address} (single local user, no login)");
    axum::serve(listener, router).await?;
    Ok(())
}
