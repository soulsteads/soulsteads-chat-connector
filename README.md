# Soulsteads Chat Connector

![Chat Connector — Build chat into your app.](assets/masthead.svg)

**[Try it](#try-it) · [Connect an app](docs/CONNECT-AN-APP.md) · [All guides](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

Connect your agent or app to chat platforms with one Rust interface. Receive
text, images, and files, decide whether to answer, and reply in the original
conversation. No agent runtime or other Soulsteads service is required.

| Chat app | Receive | Reply | Setup |
| --- | --- | --- | --- |
| Telegram | Bot API polling | Original message and forum topic | [Telegram](docs/TELEGRAM.md) |
| Slack | Signed Events API webhook | Original thread, or a new thread on the original message | [Slack](docs/SLACK.md) |
| Discord | Bot Gateway | Original message in its channel or thread | [Discord](docs/DISCORD.md) |
| Mattermost | Bot WebSocket | Original channel and thread | [Mattermost](docs/MATTERMOST.md) |
| Matrix | Incremental sync in joined, unencrypted rooms | Original event and thread | [Matrix](docs/MATRIX.md) |
| WhatsApp | Signed Business Cloud API webhook | Quoted reply to the original one-to-one contact | [WhatsApp Business](docs/WHATSAPP.md) |
| Web chat | Optional in-process provider API | Original app-owned room or thread | [Web chat](docs/WEB.md) |

## Try it

See typing, tool updates, and formatted replies in the [local web-provider test bench](docs/TEST-HARNESS.md). It runs against a deterministic test agent and is not a standalone chat app.

[![Desktop browser test bench showing a completed tool step, a formatted reply, and the checks passed by the provider](assets/web-provider-test-bench.webp)](assets/web-provider-test-bench.webp)

From the repository checkout, enable the feature for your bot and run its
example. For example, configure a dedicated Telegram bot and send it a
private `ping`:

```sh
cargo run --locked --features telegram --example telegram
```

Set `TELEGRAM_BOT_TOKEN` and `TELEGRAM_OWNER_ID` privately first. The bot
replies `pong` only to the allowed user. The setup links above give the
equivalent steps for each platform.

## Use it in your app

Start with the [developer docs](docs/README.md) for installation and the API guide.

Use [one shared API](docs/CONNECT-AN-APP.md) for agent replies, tool activity,
and typing. The connector translates Markdown for the app that will display it.
[Feed it an agent turn](docs/TURNS.md) to group and update tool activity.
Use [the attachment API](docs/ATTACHMENTS.md) to receive files and send artifacts.
[Room and interaction rules](docs/ACCESS.md) keep main chats, threads,
and privileged operations separate. [Register slash commands](docs/COMMANDS.md)
for the host web composer or supported native menus.

Each provider yields a shared `Message` and implements `Reply`. The original
destination is attached to the message, so a reply cannot be redirected using
a room name or URL typed in chat. Your app owns sender and room admission,
deduplication, queueing, and what the agent does with a message.

The crate isn't on crates.io yet. Add it from Git and enable only the
providers you use. **Your app needs no Slack, Discord, Telegram, or other chat SDK.** Provider clients, payloads, and formatting stay in this crate. Set up each provider you enable, then keep agent-facing delivery on `Chat` and the shared `Message` and `Turn` types. Your app still owns authentication, network hosting, and action permissions.

For example, add this to your app's `Cargo.toml`:

```toml
[dependencies]
soulsteads-chat-connector = { git = "https://github.com/soulsteads/soulsteads-chat-connector", default-features = false, features = ["telegram"] }
```

This repository is private. If Git can access it but Cargo can't, try
`CARGO_NET_GIT_FETCH_WITH_CLI=true cargo build` to use your Git credentials.
Pin a reviewed commit with `rev` for repeatable builds. Start from a provider
example above or see [running a connector](docs/OPERATING.md) for the shared
handler pattern. The [two-provider example](tests/multi_provider.rs) shows
Slack and WhatsApp sharing one handler without mixing up their installations
or reply destinations. To reply from a later process, see the
[restart-safe Telegram example](docs/DEFERRED.md).

The test suite uses local HTTP and WebSocket fixtures to check authentication,
message intake, and exact reply routing across all six connectors. This is
not a live-account or official-client rendering test. The [offline agent
harness](docs/TEST-HARNESS.md) lets you drive a real ACP host with repeatable
streaming, tool, approval, and failure scenarios.

Licensed under [Apache-2.0](LICENSE).
