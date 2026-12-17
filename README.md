# Soulsteads Chat

A small Rust library for receiving text from chat apps and replying in the
right conversation. It doesn't run an agent and doesn't depend on Soulsteads
Agent Messaging or ACP.

| Feature | Receive | Reply |
|---|---|---|
| `telegram` | Poll ordinary Bot API messages | Reply to the original message, in its forum topic when present |
| `slack` | Verify and decode signed Events API requests you receive | Reply in the original Slack thread, or start a thread on a top-level message |
| `discord` | Read bot text events over the Discord Gateway | Reply to the original message, using its exact channel or thread |

Enable only the provider features you use. This is a source preview; it is not
published to crates.io. WhatsApp, Mattermost, Matrix, media, slash
commands, and provider-native formatting aren't implemented yet.

## Try Telegram locally

Create a dedicated test bot, send it a private `ping`, and run:

```sh
cargo run --locked --features telegram --example telegram
```

The example reads `TELEGRAM_BOT_TOKEN` and `TELEGRAM_OWNER_ID` from the
environment. Set these privately before running. It replies `pong` only in
the owner's direct chat. This is an in-memory cursor demo; don't run it beside
a separate webhook receiver or poller for the same bot.

## Wire up Slack

Construct `slack::Slack` with the bot token, signing secret, workspace ID,
and app ID for one Slack installation. In your own HTTPS handler pass the raw
request body plus the `X-Slack-Request-Timestamp` and `X-Slack-Signature`
headers to `Slack::event`. Answer a challenge with its value. For a message,
acknowledge promptly and hand it to your application's queue or handler.
Choose the message event subscriptions for the conversations you intend to
support and grant the bot `chat:write`. This library implements Events API
webhooks, not Socket Mode.

The included example is a runnable, loopback-only webhook:

```sh
cargo run --locked --features slack --example slack
```

Set `SLACK_BOT_TOKEN`, `SLACK_SIGNING_SECRET`, `SLACK_WORKSPACE_ID`,
`SLACK_APP_ID`, `SLACK_ALLOWED_USER`, and `SLACK_ALLOWED_CHANNEL` privately
before running. The example listens at `127.0.0.1:8787/slack/events`; Slack needs
a public HTTPS endpoint, so forward only that route through a trusted reverse
proxy. It only answers `ping` from the allowed user and channel, acknowledges
before sending a reply, and suppresses duplicate events in memory. For
production, use durable queues and deduplication instead of this example's
bounded in-memory state.

## Try Discord locally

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

All providers expose the same `Message` and `Reply` interface. The sealed
reply destination can't be replaced with a room name or URL from the incoming
text. A `Receipt` means the platform accepted the API call, not that a person
read the message.

See the [Slack Events API](https://docs.slack.dev/apis/events-api/) and
[Telegram Bot API](https://core.telegram.org/bots/api) for provider setup.

## Responsibilities

You own sender/room admission, durable event deduplication and cursors, app
hosting, and any agent behavior. A valid Slack signature tells you where the
request came from, not what the author may do. A failed network request can
leave the delivery outcome unknown; the crate won't silently retry it or send
text to a different thread. Replies send text rather than rich blocks, reject oversized input, and don't
enable link previews. Discord may still render Markdown in that text; its
reply and message mention notifications are disabled.

`cargo test --locked --all-features --all-targets` exercises the providers
against local HTTP and WebSocket fixtures. This includes signed Slack events,
Telegram cursor and rate-limit behavior, and Discord Gateway heartbeats,
sender filtering, exact reply routing, and mention suppression. These are not
official-client rendering or live-account tests.

Licensed under [Apache-2.0](LICENSE).
