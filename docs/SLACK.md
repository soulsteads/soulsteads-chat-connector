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

## Native choice menus

Pass the current access policy to `Slack::post_menu`. Posting and accepting a
choice both require a Command grant in the original context.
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
