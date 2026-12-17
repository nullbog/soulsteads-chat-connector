# Matrix

Use a dedicated Matrix account that is already joined to a test **unencrypted**
room. Supply the HTTPS homeserver and its account access token privately.

```sh
cargo run --locked --features matrix --example matrix
```

The example reads `MATRIX_HOMESERVER`, `MATRIX_ACCESS_TOKEN`,
`MATRIX_ROOM_ID` (the internal ID beginning with `!`, not a `#` alias),
and `MATRIX_ALLOWED_USER_ID` (the user allowed to trigger a response).
Send a plain-text `ping` in the configured room; the example replies `pong`
to that event and stays in its Matrix thread, when present.
It doesn't accept invitations, join rooms, or need a public callback.

For application use, pass your explicitly permitted room IDs to
`matrix::Matrix::connect`. It authenticates with the configured server and
identifies the bot account with `whoami`. The connector receives ordinary
`m.text` events, excludes its own events and edits, and keeps the exact
room, target event, and thread root for `Reply`. The reply includes no
notification mentions.

Call `sync(None)` to start without replaying existing history, then pass the
latest opaque `next_batch` to `sync(Some(...))`. Production callers should
persist the cursor and deduplicate events after handling them. Matrix can
truncate a timeline; `limited_rooms` marks those rooms and the example stops
instead of pretending the batch was complete. The library does not backfill.

This is a connector for **unencrypted** rooms only. It checks current room
state before delivering incoming messages or sending replies; encrypted rooms
are not supported. Matrix doesn't offer an atomic plaintext send conditioned
on room state, so keep encryption disabled in rooms configured for this bot.
No device keys, encrypted media, formatting HTML, or live-client compatibility
is implied by the HTTP fixture tests.

See the [Matrix Client-Server API](https://spec.matrix.org/latest/client-server-api/).
