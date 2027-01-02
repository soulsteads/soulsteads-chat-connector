# Offline agent harness for chat QA

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Exercise chat interfaces using the same agent events every time, without a
model, provider account, or agent credential. Run the fixture over ACP v1
stdio for protocol checks, then connect it to your own disposable UI to see
what a user actually sees.

## Run the offline fixture

From the checkout, build the fixture and run its stdio verification with Python 3:

```sh
cargo build --locked --example agent_harness_fixture
python3 tests/agent_harness_stdio.py target/debug/examples/agent_harness_fixture
```

For a local UI check:

1. Configure the test host's ACP command to the **absolute** path of
   `target/debug/examples/agent_harness_fixture`.
2. Keep the normal test chat transport. Optionally set
   `SOULSTEADS_FIXTURE_PACE_MS=500` in the agent environment to make updates
   easier to see. CI leaves this delay off.
3. Send one of the scenarios below and compare its expected outcome.

## Choose a scenario

| Send to the fixture | What the host should see |
| --- | --- |
| `fixture:happy` | Command discovery, a plan, synthetic progress, a tool starting and completing, two reply chunks, and one final result |
| `fixture:tool-failed` | A tool that fails, followed by the agent's explanation |
| `fixture:parallel-tools` | Interleaved tool IDs with pending, running, failure, and completion states |
| `fixture:fs` | Client-side write and read requests for a single disposable test file; opt-in |
| `fixture:terminal` | Client-side create, output, wait, and release; opt-in |
| `fixture:terminal-kill` | Client-side create, kill, wait, and release; opt-in |
| `fixture:approval` | An approval request that waits for allow, deny, or cancellation; the fixture reports the decision but executes nothing |
| `fixture:cancel` | An unfinished turn that remains pending until the host cancels it |
| `fixture:long` | Long Markdown with Unicode, inline code, and emphasis for rendering and message-length tests |
| `fixture:media` | A count of input images and embedded files, followed by a small PNG and a text artifact |
| `fixture:media-verdict` | Byte-level evidence for one known PNG and one known text file at the ACP boundary |
| `fixture:rpc-error` | A protocol error without a final reply |
| `fixture:disconnect` | A tool starts, then the agent process exits without settling the turn |

## Compare attachment evidence

The strict media verdict expects the small reference PNG used by the fixture
and the UTF-8 file `Offline fixture input.\n` (including the final LF).
Use one image block and one embedded plain-text resource; the latter can
carry UTF-8 text or base64 bytes. When running through Agent Messaging's
Mattermost connector, the fixture also recognizes its labeled text-attachment
projection after the exact scenario line, preserving the file's final newline.
It does not read resource URIs or local files. Its one-line evidence includes
each file's byte count and SHA-256, never the file data, name, or URI. An
`exact` verdict means byte equality; `different` means compare the digest
against the provider's expected re-encoded image before attributing a fault.
`missing` and `invalid` are distinct no-byte verdicts. A PNG signature and
digest do not prove visual equivalence.

The fixture also tests session creation, listing, in-process history replay,
mode changes, and a reasoning-effort option. It speaks the
[ACP v1 stdio protocol](https://agentclientprotocol.com/protocol/v1/transports).
It is test-only: the fixture never executes commands itself, starts MCP
servers, accesses the working directory, or contacts a network.

## Opt in to local file and terminal checks

These scenarios are disabled unless both conditions are met:

- The client advertises the required capabilities.
- The fixture environment contains an explicit
  `SOULSTEADS_FIXTURE_CLIENT_WORKDIR` matching the session working directory.

The CI client only simulates these operations; it does not touch files or start a
real terminal. If you opt in with a real client, use a fresh temporary directory.
The host may write `soulsteads-fixture-output.txt` or run a fixed `printf` command.
Cleanup and authorization are still the host's responsibility.

## Check client recovery

For a restart/recovery check, set `SOULSTEADS_FIXTURE_REPLAY_CWD` to the
test working directory, then load the prerecorded session ID
`fixture-recovery` from a fresh fixture process. This tests the client's
reconnect and transcript handling against the same seeded state. It does
not persist the other fixture sessions.
Typing indicators, permissions granted by room, retries, and conversation
recovery are behaviors of the test host, not simulated successes. This is
not an emulator of Pi, Codex, OpenCode, or Claude Code internals, or a substitute
for testing official chat clients.

## Browser test bench

The development-only WebChat fixture has a scenario picker, transcript, and
outcome checks. It drives the same deterministic agent engine in process.
This runs the actual WebChat provider; it does not replace the stdio smoke
test or connect to a third-party chat app.

```sh
cargo run --locked --features web --example web_provider_fixture
```

Open the printed loopback URL. Send a message or choose a scenario and
select **Run scenario**. The transcript follows replies until you scroll
back. Select **Jump to latest** to resume. **Clear transcript** hides the
current rows in this tab and keeps your draft. Reload to see any rows still
retained by the provider. Tabs share the latest scenario result.

See [client-fidelity testing](testing/client-fidelity.md)
for which checks need a real app and which belong in fast CI.
