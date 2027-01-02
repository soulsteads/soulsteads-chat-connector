# Use Chat Connector in a Rust app

[Back to the project overview](../README.md)

## Try it

Follow the [Telegram setup guide](TELEGRAM.md) to configure a dedicated bot.
Set `TELEGRAM_BOT_TOKEN` and `TELEGRAM_OWNER_ID` privately in your shell.
From the repository checkout, start the example and send the bot a private
`ping`.

```sh
cargo run --locked --features telegram --example telegram
```

The bot replies `pong` only to the allowed user. For other platforms, see
the [provider setup guides](../README.md#provider-setup).

## Use it in your app

Start with the [developer docs](../docs/README.md) for installation and the API guide.

Use [one shared API](../docs/CONNECT-AN-APP.md) for agent replies, tool activity,
and typing. The connector translates Markdown for the app that will display it.
[Feed it an agent turn](../docs/TURNS.md) to group and update tool activity.
Use [the attachment API](../docs/ATTACHMENTS.md) to receive files and send artifacts.
[Room and interaction rules](../docs/ACCESS.md) keep main chats, threads,
and privileged operations separate. [Register slash commands](../docs/COMMANDS.md)
for the host web composer or supported native menus.

Each provider yields a shared `Message` and implements `Reply`. The original
destination is attached to the message, so a reply cannot be redirected using
a room name or URL typed in chat. Your app owns sender and room admission,
deduplication, queueing, and what the agent does with a message.

Add [Chat Connector from crates.io](https://crates.io/crates/soulsteads-chat-connector)
to your app's `Cargo.toml`. Select only the providers you use. The connector
includes their clients, message formats and reply handling.

If 0.4.0 is not yet on crates.io, use `0.3.0` for this example or
[use your local checkout](RELEASES.md#use-the-registry-sdk).

```toml
[dependencies]
soulsteads-chat-connector = { version = "0.4.0", default-features = false, features = ["telegram"] }
```

To try the parser before setting up a provider, run the
[command example](../CRATE-README.md#parse-your-first-command). For a local copy
of the SDK, follow the [standalone source instructions](RELEASES.md#use-the-standalone-source-sdk).
If you need an unreleased change, pin the Git dependency to a reviewed commit
using `rev` and commit your application's lockfile.

Start from a [provider
example](../README.md#provider-setup) or see [running a connector](../docs/OPERATING.md) for the shared
handler pattern. The [two-provider example](../tests/multi_provider.rs) shows
Slack and WhatsApp sharing one handler without mixing up their installations
or reply destinations. To reply from a later process, see the
[restart-safe Telegram example](../docs/DEFERRED.md).

The test suite uses local HTTP and WebSocket fixtures to check authentication,
message intake, and exact reply routing across all six connectors. This is
not a live-account or official-client rendering test. The [offline agent
harness](../docs/TEST-HARNESS.md) lets you drive a real ACP host with repeatable
streaming, tool, approval, and failure scenarios.

Licensed under [Apache-2.0](../LICENSE).
