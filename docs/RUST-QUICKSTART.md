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

Enable only the provider features you use. The versioned registry SDK is
available for use once [crates.io lists v0.3.0](https://crates.io/crates/soulsteads-chat-connector/0.3.0).
Check that listing before adding it. **Your app needs no Slack, Discord, Telegram, or other chat SDK.** Provider clients, payloads, and formatting stay in this crate. Set up each provider you enable, then keep agent-facing delivery on `Chat` and the shared `Message` and `Turn` types. Your app still owns authentication, network hosting, and action permissions.

Once version 0.3.0 is listed, add this to your app's `Cargo.toml`:

```toml
[dependencies]
soulsteads-chat-connector = { version = "0.3.0", default-features = false, features = ["telegram"] }
```

Until registry publication is confirmed, a reviewed Git revision or the
[verified standalone source archive](RELEASES.md#use-the-standalone-source-sdk)
is an alternative. For Git source, pin an exact reviewed commit with `rev`.

If your Git configuration requires the Git CLI for Cargo fetches, try
`CARGO_NET_GIT_FETCH_WITH_CLI=true cargo build` to use your Git credentials.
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
