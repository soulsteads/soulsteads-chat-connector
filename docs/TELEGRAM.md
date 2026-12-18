# Telegram

**[Chat Connector](../README.md)**  /  [All guides](README.md)


Create a dedicated test bot, send it a private `ping`, and run:

```sh
cargo run --locked --features telegram --example telegram
```

The example reads `TELEGRAM_BOT_TOKEN` and `TELEGRAM_OWNER_ID` from the
environment. Set these privately before running. It replies `pong` only in
the owner's direct chat. This is an in-memory cursor demo; don't run it beside
a separate webhook receiver or poller for the same bot.

See the [Telegram Bot API](https://core.telegram.org/bots/api).

## Native in-message choices

Once your app has admitted a registered command, call
`Telegram::post_choice_menu` with the original message, a prompt, and one to
ten `TelegramChoice` entries to display inline buttons. The connector keeps
the exact chat and topic. IDs are opaque ASCII tokens (1–48 characters:
letters, digits, underscores, hyphens); never put arguments or secrets in them.

Use `Telegram::poll_interactive` as your **one** poller. Set its last argument to
`true` if you also use [approval reactions](REACTION-APPROVALS.md), or `false`
to receive only messages and inline-button callbacks. Handle `batch.events`
in sequence: `TelegramInteractiveEvent::Message`, `Choice`, and `Reaction`
share one ordered stream so a later text command cannot jump ahead of an earlier
button click. Save `batch.next_offset` only after safely processing the batch.
Acknowledge callbacks promptly with `acknowledge_choice` to clear Telegram's spinner; acknowledging
a click is not accepting the selection. Look up the pending menu using the
configured bot and `callback.source()`, then call `pending.admit` with the
current command rules. Selections from other actors, prompts, chats, or topics
do not match. The host must still check expiry and atomically consume the
menu before dispatching a choice. If the pending menu handle is lost,
discard the selection; do not rebuild it from callback data. Approval
reactions remain a separate path with separate grants.

This uses [Telegram inline keyboards](https://core.telegram.org/bots/api#inlinekeyboardmarkup)
and [callback queries](https://core.telegram.org/bots/api#callbackquery).
Inline-mode and inaccessible-message callbacks cannot be tied to the original
chat and topic and are not admitted. The local tests exercise Bot API wire
payloads, not rendering in an official Telegram app.
