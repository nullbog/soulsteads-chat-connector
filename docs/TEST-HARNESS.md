# Offline agent harness for chat QA

Run the same agent traffic every time without a model, account, or credentials.
Build the fixture and give its executable path to an ACP v1 stdio client:

```sh
cargo build --locked --example agent_harness_fixture
python3 tests/agent_harness_stdio.py target/debug/examples/agent_harness_fixture
```

For a local UI run, configure your test host's ACP command to the absolute path
of `target/debug/examples/agent_harness_fixture`. Keep your normal test chat
transport. Set `SOULSTEADS_FIXTURE_PACE_MS=500` in the agent environment to
leave time to see the updates. CI leaves the delay off.

| Send to the fixture | What the host should see |
| --- | --- |
| `fixture:happy` | Command discovery, a plan, synthetic progress, a tool starting and completing, two reply chunks, and one final result |
| `fixture:tool-failed` | A tool that fails, followed by the agent's explanation |
| `fixture:approval` | An approval request that waits for allow, deny, or cancellation; the fixture reports the decision but executes nothing |
| `fixture:cancel` | An unfinished turn that remains pending until the host cancels it |
| `fixture:long` | Long Markdown with Unicode, inline code, and emphasis for rendering and message-length tests |
| `fixture:media` | A count of input images and embedded files, followed by a small PNG and a text artifact |
| `fixture:rpc-error` | A protocol error without a final reply |
| `fixture:disconnect` | A tool starts, then the agent process exits without settling the turn |

The fixture also tests session creation, listing, in-process history replay,
mode changes, and a reasoning-effort option. It speaks the
[ACP v1 stdio protocol](https://agentclientprotocol.com/protocol/v1/transports).
It is test-only: it never executes commands, starts MCP servers, reads the
working directory, calls a network, or persists sessions across restart.
Typing indicators, permissions granted by room, retries, and conversation
recovery are behaviors of the test host, not simulated successes. This is
not an emulator of Pi, Codex, OpenCode, or Claude Code internals, or a substitute
for testing official chat clients.
