# Telegram

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Run a small polling bot that replies only to one allowed person's private chat.
There is no public webhook to host for this example.

## Get your first reply

1. Create a dedicated test bot. Configure these values privately in your shell:

   | Setting | Value |
   | --- | --- |
   | `TELEGRAM_BOT_TOKEN` | The test bot's token |
   | `TELEGRAM_OWNER_ID` | The numeric user ID of the allowed human |

2. Stop other pollers and webhook receivers for that bot. From the crate
   checkout, start the example:

   ```sh
   cargo run --locked --features telegram --example telegram
   ```

3. Send `ping` to the bot in the owner's private chat. Expect a single `pong`
   reply. A different sender or chat must not receive one.

This is an in-memory cursor demo, not a durable job queue. Do not run it beside
another intake worker for the same bot.

See the [Telegram Bot API](https://core.telegram.org/bots/api).

## Check polling readiness before startup

An app can explicitly call `Telegram::check_readiness().await` before
starting its poller. It verifies the bot identity using `getMe` and checks
`getWebhookInfo` without consuming updates or changing provider settings.

| Result | Meaning |
| --- | --- |
| `TelegramReadiness::PollingReady` | Verified bot, no webhook at the time of the check |
| `ActiveWebhook` | Do not start polling |
| Connector `Error` | Readiness was not verified; sanitized failure details |

Each request has an eight-second deadline and a 32 KiB response limit; the
entire check uses at most two requests and ten seconds.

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

1. Use `Telegram::poll_interactive` as your **one** poller. Set the last argument
   to `true` if you also use [approval reactions](REACTION-APPROVALS.md), or
   `false` for messages and inline-button callbacks only.
2. Handle `batch.events` in sequence. `TelegramInteractiveEvent::Message`,
   `Choice`, and `Reaction` share one ordered stream, so later text cannot
   jump ahead of an earlier click. Save `batch.next_offset` after safely
   processing the batch.
3. Call `acknowledge_choice` promptly to clear Telegram's spinner. This is not
   acceptance of a choice. Look up the pending menu with the configured bot
   and `callback.source()`, then call `pending.admit` with current command rules.
4. Check expiry and atomically consume the menu before dispatching its choice.
   A different actor, prompt, chat, or topic does not match. If the pending
   handle is lost, discard the selection rather than rebuilding it from the callback.

Approval reactions use separate grants and remain a separate path.

This uses [Telegram inline keyboards](https://core.telegram.org/bots/api#inlinekeyboardmarkup)
and [callback queries](https://core.telegram.org/bots/api#callbackquery).
Inline-mode and inaccessible-message callbacks cannot be tied to the original
chat and topic and are not admitted. The local tests exercise Bot API wire
payloads, not rendering in an official Telegram app.
