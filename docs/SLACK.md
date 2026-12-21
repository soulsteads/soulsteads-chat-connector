# Slack

**[Chat Connector](../README.md)**  /  [All guides](README.md)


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

## Reply after a restart

After authorizing a message, save the destination with the job **before**
acknowledging the event. Your host selects the route at admission:

- `slack.seal_reply(&message, &key)?` matches `Reply::reply`: reply in the
  existing thread or start one under a top-level message.
- `slack.seal_reply_in_context(&message, &key)?` matches
  `Chat::respond_in_context`: keep main-channel messages in main and replies
  in their original thread.

A later process configured for the same workspace and app can call
`slack.reply_to_sealed(&target, &key, text).await?` for plain text or
`slack.respond_to_sealed(&target, &key, markdown).await?` for agent Markdown.
Neither call accepts a destination override. These handles are for ordinary
message replies, not slash command response URLs or expiring interactions.

Use a persistent, random 32-byte key unique to the installation, separate
from Slack credentials and the job store. The handle authenticates routing
IDs but does not encrypt them. Keep it private. Rotate bot credentials without
changing the sealing key; changing the key invalidates outstanding handles.
The handle contains neither message text nor credentials. It is reusable,
not a job ID or permission to send. Deduplicate by installation and event ID,
check expiry and current authorization, and record attempts before sending.
Reconcile an interrupted attempt instead of blindly retrying it.

### Host inbox example

The [Slack inbox example](../examples/slack_inbox/host.rs) shows where to
store admitted events and how to avoid a second send after a restart. It
uses local files, not a database dependency in the connector. Run the offline
checks without credentials or a Slack account:

```sh
cargo test --locked --features slack --example slack_inbox
```

The tests verify signed fixture events, race two processes and simulate a
provider by counting invocations. They stop workers immediately before and
after the simulated send. Neither restart is allowed to post again.

For a controlled Unix integration, build with `cargo build --locked --features
slack --example slack_inbox`. Use one trusted, private local directory (mode
`0700`) per installation, set `SLACK_INBOX_DIR` to its path and keep a random
32-byte `SLACK_INBOX_KEY_HEX` (64 hex digits) outside it. Use the workspace,
app, allowed user and channel settings above. Keep the same configuration
across workers. The host authenticates the job header against these settings.

- `slack_inbox admit` reads the exact Events API body on stdin. Pass the
  original timestamp and signature headers through `SLACK_REQUEST_TIMESTAMP`
  and `SLACK_SIGNATURE`. The caller handles HTTP and challenges separately.
  Only the allowed user's exact `ping` in the allowed channel is eligible.
  For that event, acknowledge only after `queued` or `duplicate` and a
  successful exit. A conflicting route for the same event is an error.
- `slack_inbox list` recovers event IDs and states across restarts.
  `slack_inbox status EVENT_ID` inspects one job. Both are local, need no
  bot token or signing secret, and produce private output.
- **`slack_inbox reply EVENT_ID` sends a real `pong`.** Like `admit` it needs
  the bot token and signing secret. Only a `Pending` job admitted at most
  five minutes ago can be claimed. A synced attempt record precedes the send.
  `Accepted` records the Slack timestamp, not a read receipt. `Unknown` means
  in progress or unresolved, including a worker that died before sending.
  Check Slack and the worker before taking any manual action. Never delete
  the record to retry.

This is a small single-host example, not exactly-once delivery. It assumes
stable app-owned paths, cooperative directory locking, reliable file and
directory sync, and no other writers. The attempt and receipt rely on that
trusted storage. Damage, a changed allowlist or a partial record can require
operator recovery; preserve the evidence. Restoring an older copy or removing
jobs can lose deduplication history. Use a transactional store for multiple
hosts or sustained traffic.

## Native choice menus

Pass the current access policy to `Slack::post_menu`. Posting and accepting a
choice both require a Command grant in the original context on either transport.
Use `MenuStyle::Dropdown` (up to 25 options) or
`MenuStyle::Buttons` (up to 5 buttons). The message stays in the originating
channel or exact existing thread. The app needs `chat:write` and Slack
Interactivity enabled. Slack's classic slash commands cannot run inside
threads; these are Block Kit message controls, not slash commands.

Keep the returned `PostedMenu` in your application's pending state. On
`block_actions`, pass the original form body, Slack timestamp, and signature
to `Slack::menu_action` alongside the corresponding handle and current access policy. The crate matches
the installation, originating actor, channel, posted message, any supplied
thread reference, and offered choice. Acknowledge Slack promptly. The host
must enforce authorization, expiry and atomic single-use before dispatching
the choice. Nothing runs automatically.

## Approval reactions

Enable the bot's `reaction_added` event and grant `reactions:read`,
`reactions:write`, and `chat:write`. Call `Slack::post_approval_reactions`
on an admitted message to offer ✅ / ❌ in its channel or exact existing
thread. Keep the returned prompt handle alongside the pending action. If
either reaction could not be seeded, the prompt was already posted; do
not retry it blindly.

Use `approval_reaction` on the original signed Events API body and the
stored prompt handle. Slack reaction events identify the selected message
by channel and timestamp; the original thread comes from your handle,
not from a user-supplied ID. Removal events and unrelated reactions are
not decisions. Acknowledge Slack promptly. Recheck current approval
policy, deduplicate deliveries, enforce expiry, and atomically claim the
pending action in the host before executing anything.

## Native slash commands

Create the command catalog in the host, then configure Slack with a dedicated
HTTPS POST endpoint. To add the commands to an existing app manifest,
merge `slack_slash_manifest_fragment` into its features and add the requested
`commands` scope without replacing existing configuration. The crate never
creates, updates, or installs an app. The same catalog is required at ingress.

On the endpoint, cap the request body before reading it and call
`Slack::slash_command` with the raw bytes and the original Slack timestamp,
signature, and Content-Type. This verifies the signature before decoding the
form, checks the configured workspace and app, and requires a current
main-chat `Interaction::Command` rule for the exact channel and sender.
Deduplicate the returned `replay_key` atomically before performing work,
acknowledge promptly (Slack requires three seconds), and apply any additional
action-specific permissions.

For a quick result, return HTTP `200` with `Content-Type: application/json`
and explicitly mark the response private to the invoking user:

```json
{"response_type":"ephemeral","text":"Reasoning set to high."}
```

The [loopback host example](../tests/slack_native_slash.rs) exercises this
response, deduplicates repeated deliveries with an empty `200` acknowledgment,
and rejects invalid signatures without sending a chat reply. Run it locally:

```sh
cargo test --locked --features slack --test slack_native_slash
```

Keep the initial response within Slack's three-second deadline; don't wait
for an agent to complete a long-running task. This API does not support sending delayed
private results: it does not expose Slack's `response_url`, trigger ID, or
deprecated token. If you need delayed private results, use a separately
supported private delivery path. Never fall back to a public channel post.

Slack does not deliver custom slash command callbacks in message threads.
There, button/list workflows are separate, and slash-like text that Slack
delivers via a normal message event remains text with its original thread.
Never promote a thread event to a top-level command or loosen its policy.
Enterprise-wide installations and Socket Mode slash callbacks are not
covered by this signed HTTPS adapter.

[Slack slash commands](https://docs.slack.dev/interactivity/implementing-slash-commands/) ·
[App manifest](https://docs.slack.dev/reference/app-manifest/)

## Native slash commands in Socket Mode

Enable Slack Socket Mode in your Slack app and register the commands in the
Slack app settings without a Request URL. Include the `commands` scope and
create an app-level token with `connections:write`. Use the same app and
workspace when constructing `Slack`. Pass that app-level token directly to
`Slack::connect_socket_mode`; the crate does not read environment files, install
apps, or change Slack settings.

Build with the `slack-socket-mode` feature and pass the same command catalog
and access policy to `SlackSocketMode::next`. The authenticated stream can
deliver ordinary messages and native commands, without running an HTTP
webhook or a second connection for those messages.

In the command decision callback, promptly claim the invocation's `replay_key`
in the host and return `Ignore` for replays or `Accept` for a new invocation.
If an immediate response is appropriate, return `AcceptWithPrivateReply`;
the library sends an explicitly ephemeral response when Slack permits a
response payload, otherwise just an empty ACK. Never run agent/model work
inside the decision callback: Slack requires acknowledgement within three
seconds. Process the returned command only after `next` returns it. A socket
write is not confirmation of client delivery. Do not retry an uncertain ACK
or post a public replacement. This API does not expose delayed-response URLs.

On disconnect or a failed ACK, discard the socket and reconnect with
`connect_socket_mode` using the same installation and replay store. The host
owns backoff, cancellation, reconnect and runner lifecycle; use one intake
worker per app unless you intentionally distribute events and share deduplication.
The same stream also returns `Choice` and `ApprovalReaction` candidates
with an empty ACK. Use the channel and post timestamp to look up the exact
pending `PostedMenu` or `ApprovalPrompt`; call the candidate's `authorize`
with current policy. A choice needs a Command grant and a reaction needs
an Approval grant. Check expiry and claim the replay key/event ID and
pending action atomically before applying a result. The ACK is transport
only, not authorization or a durable host receipt. Unsupported interactions
and reaction removals are ACKed and ignored. This does not update an app's
event subscriptions; configure Slack's interactivity and `reaction_added`
subscription if you want those events.

### Persist before acknowledging

Use `next_with_admission` instead of `next` when an ACK must wait for your
inbox commit. `next` still acknowledges messages and interaction candidates
before your application sees them. Neither API makes a reply handle durable.

The admission callback receives a reference to each supported event. Check
policy and pending prompts, extract owned job fields, then return a future
that commits the job and its installation-scoped event ID or replay key in
one transaction. Do not use the envelope ID: it can change on redelivery.

- Return `Ok(SlackSocketDecision::Accept)` after commit. Only commands may
  add a private ACK response. Consume the job from your inbox, **not** a
  second time when the event is returned.
- Return `Ok(SlackSocketDecision::Ignore)` to ACK a duplicate or denied
  event and keep listening. Unsupported envelopes still get an empty ACK.
- Return `Err` on storage failure. The connector withholds the ACK and
  retires the socket. Reconnect on error or cancellation. Admission and ACK
  share 2.5 seconds; keep the callback nonblocking and defer slow work.

A timed-out commit or ACK can have taken effect. Check the inbox on restart;
do not assume Slack will redeliver or that a failed ACK rolled back a job.

[Slack Socket Mode](https://docs.slack.dev/apis/events-api/using-socket-mode/) ·
[App-level token scope](https://docs.slack.dev/reference/scopes/connections.write/)
