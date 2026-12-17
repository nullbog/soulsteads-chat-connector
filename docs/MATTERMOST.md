# Mattermost

Create a dedicated [Mattermost bot account](https://docs.mattermost.com/developers/integrate/reference/bot-accounts)
and add it to a test channel where it can read and post. Provide the site's HTTPS
URL (including any installation subpath, not `/api/v4`), bot token and user ID,
and the test channel's and test user's IDs:

```sh
cargo run --locked --features mattermost --example mattermost
```

Set `MATTERMOST_SITE_URL`, `MATTERMOST_BOT_TOKEN`,
`MATTERMOST_BOT_USER_ID`, `MATTERMOST_ALLOWED_CHANNEL_ID`, and
`MATTERMOST_ALLOWED_USER_ID` privately. The bot replies `pong` in the original
thread only when the allowed user sends `ping` in that channel. It verifies
the bot token and authenticates a WebSocket directly, so there is no public
webhook to host. It filters bot, webhook, system, and empty posts. Reconnect
and backfill are not automatic.

Mattermost may still render Markdown and link previews according to server
settings. Replies break actionable @ mentions and request silent delivery on
servers that support it.
