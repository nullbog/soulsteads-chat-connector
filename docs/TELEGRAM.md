# Telegram


Create a dedicated test bot, send it a private `ping`, and run:

```sh
cargo run --locked --features telegram --example telegram
```

The example reads `TELEGRAM_BOT_TOKEN` and `TELEGRAM_OWNER_ID` from the
environment. Set these privately before running. It replies `pong` only in
the owner's direct chat. This is an in-memory cursor demo; don't run it beside
a separate webhook receiver or poller for the same bot.

See the [Telegram Bot API](https://core.telegram.org/bots/api).
