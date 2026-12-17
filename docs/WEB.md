# Web chat provider API

Enable the `web` feature to use `soulsteads_chat_connector::web::WebChat` inside an
existing application such as Agent Messaging. The crate provides a bounded,
in-memory chat transport and transcript projection. It does not serve HTTP,
ship a frontend, or create a workspace.

## Wire it into your host

1. After authenticating a request, resolve its room and optional thread in your
   app. Create one `WebChat::new(room_id)` for a main timeline, or one
   `WebChat::for_thread(room_id, thread_id)` for a thread. Reuse that instance
   for the route, and continuously consume its bounded receiver. Room and
   thread IDs label messages; they do not grant access.
2. Accept a message through `submit(verified_actor_id, text)` or
   `submit_with_attachment(verified_actor_id, caption, attachment)`. The
   receiver yields a regular `Message` with its room, optional thread, and
   original reply route. Associate event IDs with the host route: IDs are
   scoped to the provider instance rather than globally unique.
3. Feed the agent's events through `Turn`, or use `Chat` to post replies,
   tool notices, and typing signals. Use `AttachmentChat` to receive the
   incoming file or reply with one. Do not act on a user event until the host
   has admitted it.
4. After checking read access, call `snapshot_after(cursor)`. Use cursor
   zero to start, retain the returned cursor only for this instance, and
   refresh from the returned retained rows when `gap` is true. Changed rows
   keep their message ID. Fetch files with `retained_attachment(row_id)`
   only after authorizing access to the same host-selected route.

Typing expires and clears when a reply is delivered. Streamed deltas and the
final answer share one row; update rows by ID rather than adding one per delta.
The provider retains up to 64 transcript rows, 32 pending incoming messages,
and 16 MiB of transcript attachments. It can evict rows sooner to fit the
attachment budget. Files are limited to one per message and 2 MiB each; snapshots
carry metadata, not file bytes. These are per-instance limits, not global host
quotas. Retained state disappears when the provider instance is dropped.

Use your own routes, session checks, and durable history. The host also owns
backpressure handling, deduplication, storage, agent scheduling, approval
decisions, and restart recovery. Render inbound and plain strings as text. If
your UI consumes the formatted projection, constrain it to your normal HTML
allowlist. See [attachments](ATTACHMENTS.md) for the shared file contract.

## Provider verification

The Rust suite covers room and thread isolation, per-route snapshots and
files, and in-place status and reply updates. A development-only fixture
connects the public API to loopback HTTP so Chromium can exercise the same
operations at mobile and desktop widths. It is not a deployable chat app.
Install Python Playwright and Chromium, then run from the checkout:

```sh
cargo build --locked --features web --example web_provider_fixture
python tests/web_browser.py target/debug/examples/web_provider_fixture
```

Set `CHROMIUM_EXECUTABLE` if using an existing browser binary. The fixture
uses synthetic agent events and does not run shell commands or contact a
model. Do not expose it through a proxy or port forward.

## Agent Messaging integration seam

Keep the existing authenticated Workspace routes, session/agent selection,
and SQLite turn history in Agent Messaging. In its Workspace turn handler,
map the authorized conversation ID to the provider instance, then admit the
message and feed the worker's text chunks, tool events, and final result
through Chat's turn API. Its existing Workspace sink can translate the
provider's ephemeral projection into the UI's live activity model. The
durable turn result remains the Workspace worker's responsibility.

Do not replace Workspace endpoints with the fixture or expose provider IDs
as authentication credentials. Do not let a provider queue acknowledge a
turn that Workspace failed to persist. Keep the browser-facing routes and
approval/cancellation handlers in the host. The separate-app test
`tests/web_host_provider.rs` verifies the library boundary; it does not
claim that the public Messaging workspace already consumes this private
crate.

## Approval controls

Use `post_approval_prompt` to create the exact pending row after checking the actor's Approval policy. Render approved buttons beside `prompt_id()` in your host UI; the library does not ship a production HTTP server. Route each click through your authenticated session and pass its actor to `admit_approval_click`. The adapter checks actor, instance, row, policy and expiry, and consumes the in-memory handle once. The host owns durable approval state and any execution.

For an account-free browser check, build the loopback-only example and run Playwright:

```sh
cargo build --locked --features web --example web_approval_fixture
python3 tests/web_approval_browser.py target/debug/examples/web_approval_fixture
```
