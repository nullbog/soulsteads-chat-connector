# Discord

Use a dedicated test bot and allow messages from one user:

```sh
cargo run --locked --features discord --example discord
```

Set `DISCORD_BOT_TOKEN`, `DISCORD_BOT_USER_ID` (the bot's own Discord ID),
and `DISCORD_ALLOWED_USER_ID` privately. Send the bot a direct `ping`; the
example replies `pong` only to that user. It uses Discord's outbound Gateway
connection and needs no public webhook. See the [Discord Gateway guide](https://docs.discord.com/developers/events/gateway).

For messages in servers, explicitly choose `discord::Scope::DirectAndGuildMessages`,
enable the Message Content intent in the Discord Developer Portal, and grant
the bot access to the channels and threads it should use. The crate keeps
heartbeats running even while your handler works. If the connection is lost
or the bounded queue fills, the stream reports an error. The caller owns
reconnect backoff.

## Recover an interrupted connection

Keep the same `Discord` connector. Read `Gateway::next_message` until it
returns an error so queued events are drained, then call
`Gateway::take_recovery`:

- `Recovery::Resume(mut ticket)`: use `discord.resume(&mut ticket).await`
  after your chosen backoff. Keep draining `next_message` during replay.
  `Gateway::resume_status()` reports `Resumed` only after Discord confirms
  the replay is complete.
- `Recovery::Gap`: Discord can't replay from that session. Report that
  events may be missing, then explicitly `connect` again if appropriate.
- `Recovery::Stop`: inspect the terminal error rather than reconnecting
  blindly.

A ticket is only for an in-process disconnect, not persistence across an app
restart. Even when Discord resumes successfully, your application should
deduplicate work by bot installation and event ID. Discord can expire resume
sessions, and this crate doesn't shard or fetch history. Recovery never
retries a REST reply with an unknown delivery outcome.
