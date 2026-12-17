# Connect a Rust app

Choose the Cargo feature for the connector you run. The app configures its
credentials and approves which sender and conversation IDs can use it.
After a connector yields an approved message, use the same operations for
every provider. For a full run with repeated tool updates and one final reply,
use [the turn API](TURNS.md).

```rust
use soulsteads_chat::{Chat, Error, Message, TypingOutcome, format::{ToolPreview, ToolStatus}};

async fn reply_to_agent_output(
    chat: &dyn Chat,
    message: &Message,
    agent_text: &str,
) -> Result<(), Error> {
    // Typing is optional and never posts a substitute chat message.
    match chat.indicate_typing(message).await {
        Ok(TypingOutcome::Sent | TypingOutcome::Unsupported) => {}
        Err(error) => eprintln!("Could not indicate typing: {error}"),
    }

    chat.show_tool(message, "exec_command", ToolStatus::Completed, ToolPreview {
        // Supply only command text safe for the conversation.
        command: Some("cargo test --locked"),
        ..ToolPreview::default()
    }).await?;
    chat.respond(message, agent_text).await?;
    Ok(())
}
```

`respond` translates the agent's Markdown for the message's original chat
app. It does not execute HTML, replay an uncertain delivery, or invent a
destination. `show_tool` uses the same icons and status labels across apps.
Supply output only when the user should see it. Use the lower-level `Reply`
interface if you intentionally don't want the Markdown translator.

[Discord's managed listener](DISCORD.md) handles Gateway heartbeats and
resume. The app sees a normal message or an explicit gap, not a WebSocket
packet. Other providers use the setup guides for their own inbound delivery.
See [formatting](FORMATTING.md) and [typing](TYPING.md) for provider limits.

Use [`AttachmentChat`](ATTACHMENTS.md) when your handler also needs to receive
images or files and return artifacts. It includes all `Chat` operations.
