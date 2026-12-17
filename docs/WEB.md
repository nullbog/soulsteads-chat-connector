# Web chat

Enable the `web` feature for a self-contained browser conversation transport.
No Agent Messaging workspace, ACP, or chat account is required.

```sh
cargo run --locked --features web --example web_chat
```

Open **http://127.0.0.1:8789** and send a message. This local fixture displays
a short typing indicator and a formatted reply. For another port, set
`WEB_CHAT_PORT` first. The included server is a single local demo, not a public
endpoint. Any process on the machine can use its loopback port; don't proxy or
tunnel it. The server rejects foreign Host/Origin values and does not permit
browser cross-origin requests.

For an authenticated application, create one `WebChat` per conversation.
Use your own session/authentication middleware to select the authorized
conversation and actor. Submit text through
`chat.submit(authenticated_actor_id, text)`, and consume the bounded receiver.
Each accepted event is a regular `Message`; use the shared `Chat` interface
to reply, show tool notices, and signal typing through that same instance.
An identically named conversation cannot deliver someone else's reply.
Read `chat.snapshot_after(cursor)` only after checking the reader's
authorization. Start with cursor `0`, then keep the returned cursor. A gap
means part of the transcript is no longer available.

This transport holds at most 64 transcript rows and 32 pending incoming
messages, and it coerces neither stored identity nor route data from the demo
browser. An exhausted inbox refuses the new input instead of claiming success.
Retained reply edits keep the same message ID; polling clients replace those
rows by ID and advance the stream cursor. `Turn::handle(AgentEvent::TextDelta(..))`
updates the browser reply in place. The final event settles that same row,
without a duplicate message. Typing expires automatically and
clears on a new reply. Stores, access rules, retry/deduplication policy, agent
scheduling, permission prompts, and restart recovery belong to the app.
The demo keeps [file attachments](ATTACHMENTS.md) in memory. Images and regular
files are downloadable in the conversation, up to 2 MiB per file.

Browser UI uses text for ordinary messages and a narrow HTML allowlist for the
common renderer. Don't inject fallback or inbound text as HTML in your own app.


## Verify in Chromium

The locked Rust suite exercises the real local HTTP routes, isolated
conversations, typing, and replace-in-place stream updates. For the
desktop and narrow browser check, install Python Playwright and Chromium,
then run:

```sh
cargo build --locked --features web --example web_chat
python tests/web_browser.py target/debug/examples/web_chat
```

The browser check feeds synthetic tool events, not shell commands. It verifies
that the terminal notice keeps its row when it completes, that tool input and
output stay hidden by default, and that streaming settles into one reply.
Set `CHROMIUM_EXECUTABLE` if using an existing Chromium binary.
