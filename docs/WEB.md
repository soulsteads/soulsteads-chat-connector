# Web chat provider API

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Embed a chat transcript and reply pipeline in your existing web application
with the `web` feature and `soulsteads_chat_connector::web::WebChat`. This is a
bounded, in-memory chat transport and transcript projection, not a web server,
frontend, or workspace manager.

Your host owns authentication, routing, storage and agent scheduling. The
provider supplies normalized messages, replies and ready-to-render transcript
rows inside the route your host has authorized.

The WebChat and approval fixtures serve a loopback UI by default. Run either
with `--no-web-ui` or `SOULSTEADS_WEB_UI=false` to exit without binding a port.
Apps embedding `WebChat` control their own listener and routing.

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

## Update the transcript and respect limits

Typing is tracked per inbound event in its selected route. It expires after
five seconds unless renewed, and a delivered reply clears only its own event.
Call `stop_typing(&origin)` when work is cancelled, fails, or finishes by editing
a previously posted row rather than delivering a new reply. A snapshot reports
typing while any retained event in that route is active.

Streamed deltas and the final answer share one row. Update rows by ID instead
of adding one per delta.

| Per-instance limit | Value |
| --- | --- |
| Retained transcript rows | 64 |
| Pending incoming messages | 32 |
| Retained attachment bytes | 16 MiB |
| Attachments per message | One, up to 2 MiB |

Rows may be evicted earlier to fit the attachment budget. Snapshots expose
file metadata, not bytes. These are not global host quotas, and all retained
state disappears when the provider instance is dropped.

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
claim that the released Messaging Workspace already consumes this provider.

## Approval controls

1. Check the actor's Approval policy and call `post_approval_prompt` to create
   the exact pending row.
2. Render approved controls beside `prompt_id()` in your host UI.
3. Derive each click's actor from the authenticated host session and pass it
   to `admit_approval_click`. The adapter checks actor, instance, row, policy
   and expiry, and consumes the in-memory handle once.

The host owns the HTTP routes, durable approval state and any execution.

For an account-free browser check, build the loopback-only example and run Playwright:

```sh
cargo build --locked --features web --example web_approval_fixture
python3 tests/web_approval_browser.py target/debug/examples/web_approval_fixture
```

## Ordinary choice menus

Use `post_choice_menu` for host-defined command choices. Pass the originating
message, prompt, `WebMenuStyle::Buttons` (up to five choices) or
`WebMenuStyle::Dropdown` (up to 25), `WebMenuChoice` IDs and labels, a TTL of
at most 15 minutes, and the current access policy. Only an explicit Command
grant for the source actor and context can post a menu or select a choice.
Approval and Text grants do not authorize a choice.

Keep one `WebPendingMenu` on the server. After verifying the viewer is allowed
to see the menu, render `choices()` as plain text next to `prompt_id()` in its
original room or thread. Never use the IDs or labels as code or HTML. On a
click, derive the actor from the authenticated session, look up the exact
WebChat instance and pending handle, then call `admit_choice_click` with the
received row and choice IDs and the latest policy. Only the offered choice
ID is returned, once; lost, consumed, expired, or evicted menus cannot be used.
The library provides neither HTTP endpoints nor execution. The host owns
renderer, authentication, durable state, and dispatch.
