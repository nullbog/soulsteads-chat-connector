# Slack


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

See the [Slack Events API](https://docs.slack.dev/apis/events-api/).
