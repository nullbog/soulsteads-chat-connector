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
reconnect backoff; this preview does not resume, shard, or backfill events.
