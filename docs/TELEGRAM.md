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

## Check polling readiness before startup

An app can explicitly call `Telegram::check_readiness().await` before
starting its poller. It verifies the bot identity using `getMe` and checks
`getWebhookInfo` without consuming updates or changing provider settings.
`TelegramReadiness::PollingReady` means the configured bot was verified and
had no webhook at the time of the check; `ActiveWebhook` means the app must
not start polling. Request failures return the connector's sanitized
`Error`. Each request has an eight-second deadline and 32 KiB response
limit; the entire check uses at most two requests and ten seconds.

The caller still owns credential storage, authorization, exclusive polling,
cursor persistence, and coordinated replacement of an existing poller.
A readiness result is not proof of live delivery or permission to change a
webhook. Use the existing token constructor; it accepts a positive numeric
bot identifier up to 20 digits and an ASCII secret up to 128 characters.
The check never changes the default behavior of the constructor or polling.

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
