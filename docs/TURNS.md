# Send an agent turn to chat

After your app admits a message, bind its connector and the original event
to a single turn. Give it updates from your agent, not platform API calls:

```rust
use soulsteads_chat::{AgentEvent, Chat, Error, Message, ToolDisplay, ToolUpdate, Turn};
use soulsteads_chat::format::ToolStatus;

async fn present(chat: &dyn Chat, event: &Message, answer: &str) -> Result<(), Error> {
    let mut turn = Turn::new(chat, event, ToolDisplay::default());
    let _ = turn.handle(AgentEvent::Typing).await;

    let mut started = ToolUpdate::new("call-1", "exec_command", ToolStatus::Running);
    started.command = Some("cargo test --locked"); // Approved preview, not output
    turn.handle(AgentEvent::Tool(started)).await?;
    turn.handle(AgentEvent::Tool(ToolUpdate::new(
        "call-1", "exec_command", ToolStatus::Completed,
    ))).await?;
    let delivery = turn.handle(AgentEvent::Final(answer)).await?;
    // TurnDelivery::Finished separates a confirmed reply from an activity error.
    let _ = delivery;
    Ok(())
}
```

Reuse a call ID for updates. Give different calls the same `repeat_group`
only when they should be counted together. A nonzero terminal exit code
marks that completed call failed. Use `Interrupted` when a turn ends without
a reply; running or pending activity becomes incomplete, not successful.

Telegram, Slack, Discord, Mattermost, and Matrix update the original activity
message. Connectors without edits send one summary at the end instead of
reposting every change. A failed or unacknowledged activity write is never
replayed, and a failed edit does not create a new notice. The same rules hold
when a caller cancels an in-flight write. The host owns receipt reconciliation.

Pages hold up to four rows, with at most 64 calls per turn. Approved command
previews show a bounded first line. Arbitrary tool input and output are off
by default and separately configurable; nothing is inferred from an adapter's
title or printed output. Only pass previews authorized for the conversation.

The crate owns delivery, rendering, and grouping. The host owns agent-protocol
event translation, permissions, user approval, work scheduling, and durable
turn state. The [connector test migration notes](testing/connector-migration.md)
record which checks are moving and which integration coverage stays with
Agent Messaging.

With the optional [web transport](WEB.md), feed raw `TextDelta` chunks to
update a single browser reply. Other connectors buffer the chunks and wait
for `Final`; an empty final body uses the buffered output.
