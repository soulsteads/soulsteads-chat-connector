# Soulsteads Chat Connector

🌐 [English](README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [日本語](README.ja.md) · [Deutsch](README.de.md) · [Bahasa Indonesia](README.id.md) · [Русский](README.ru.md) · [Français](README.fr.md)

![Chat Connector — Build chat into your app.](assets/masthead.svg)

**[Try it](#try-it) · [Connect an app](docs/CONNECT-AN-APP.md) · [All guides](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

**Build one chat integration for multiple platforms.**

Soulsteads Chat Connector is a Rust SDK for connecting your own app to Slack, Telegram, Discord and other supported chat platforms. Reuse your message handling while the library receives messages, adapts replies and routes them back to the original conversation. Your app owns access, behavior and hosting. It's not a standalone bot or agent runtime.

[Use the SDK](#use-it-in-your-app) · [Try an example](#try-it)

[![Desktop browser test bench showing a completed tool step, a formatted reply, and the checks passed by the provider](assets/web-provider-test-bench.webp)](assets/web-provider-test-bench.webp)

*Shown: the [local web-provider test bench](docs/TEST-HARNESS.md) with a deterministic test agent, not a standalone chat app.*

[Build and test the container image](docs/container-image.md)

## What you can build

- **One help assistant for two audiences.** Let your team ask questions in
  Slack and your community ask in Discord. Use the same question-and-answer
  logic for both; replies stay with the original thread or message.
- **A chat workflow that handles files.** Let someone send a screenshot with a
  question, then send back a report in the same conversation. Use the shared
  attachment interface where supported instead of adding upload logic for
  every chat app.
- **Progress people can follow.** While an agent works, show a typing indicator
  or a short update about what it’s doing, where the platform supports it.
  Write the reply once in Markdown and let the connector adapt the formatting.
- **Chat inside your own app.** Use the web provider with the same reply logic
  as your chat integrations. You keep control of login, the browser interface,
  and saved history.

Add providers as you need them without changing how your app decides what to
do with a message. Each provider still needs its own setup.

## Try it

Explore typing, tool updates and formatted replies with the local web-provider test bench shown above.

[Run the Telegram example](docs/RUST-QUICKSTART.md#try-it) to make a dedicated bot answer a private ping from one allowed user.

**Linux compatibility**

- **Tested:** Ubuntu x86-64 and ARM64: v0.2.1 package tests passed. Arch x86-64: v0.2.0 installer passed; v0.2.1 version check passed.
- **Requirements:** glibc 2.39+, Bash, curl, tar, coreutils and CA certificates. Omarchy is expected to work; not tested separately.
- **Installs:** The stable, pinned local developer test tools only. No service startup or crate publication.

```bash
curl -fsSL https://raw.githubusercontent.com/soulsteads/soulsteads-chat-connector/main/install.sh | bash
```

Run the same command to upgrade to the version pinned by the suite installer.

## Provider setup

| Chat app | Receive | Reply | Setup |
| --- | --- | --- | --- |
| Microsoft Teams | Authenticated Agents SDK activities | Original conversation and activity | [Teams host guide](docs/TEAMS.md) |
| Telegram | Bot API polling | Original message and forum topic | [Telegram](docs/TELEGRAM.md) |
| Slack | Signed Events API webhook or Socket Mode | Original thread, or a new thread on the original message | [Slack](docs/SLACK.md) |
| Google Chat | Verified app interactions and Workspace events | Quoted message, same thread or private command reply | [Google Chat](docs/GOOGLE-CHAT.md) |
| Personal WeChat | Owner QR pairing and iLink polling | Direct ClawBot reply with source context | [Pair a personal account](docs/WECHAT-PERSONAL.md) |
| WeChat | Verified Official Account callbacks | Direct customer-service message to the source OpenID | [WeChat](docs/WECHAT.md) |
| Discord | Bot Gateway | Original message in its channel or thread | [Discord](docs/DISCORD.md) |
| Mattermost | Bot WebSocket | Original channel and thread | [Mattermost](docs/MATTERMOST.md) |
| Matrix | REST sync or the SDK gateway with optional encryption | Original event and thread | [Matrix](docs/MATRIX.md) · [Gateway](docs/MATRIX-NATIVE.md) |
| WhatsApp | Signed Business webhook or a linked device on Unix | Quoted Business reply or same-chat linked-device reply | [Business](docs/WHATSAPP.md) · [Linked device](docs/WHATSAPP-LINKED-DEVICE.md) |
| Web chat | Optional in-process provider API | Original app-owned room or thread | [Web chat](docs/WEB.md) |

## Use it in your app

Install [Chat Connector from crates.io](https://crates.io/crates/soulsteads-chat-connector).
The default build provides shared types and command parsing. Enable a feature for
each provider your app uses. For example, add Telegram with Cargo.

```sh
cargo add soulsteads-chat-connector --no-default-features --features telegram
```

[Run a local example](CRATE-README.md#parse-your-first-command) without a chat account or
[browse the API](https://docs.rs/soulsteads-chat-connector).

| For this integration | Enable |
| --- | --- |
| Bot polling, webhooks, Gateway and chat replies | `telegram`, `slack`, `discord`, `mattermost`, `matrix` or `whatsapp` |
| Google Chat, WeChat Official Accounts and personal WeChat | `google-chat`, `wechat` and `wechat-personal`, independently selectable |
| Microsoft Teams with a host-provided transport | `teams` |
| Slack Socket Mode | `slack-socket-mode` |
| Matrix SDK gateway, with optional end-to-end encryption | `matrix-native-gateway` and optionally `matrix-native-encryption` |
| WhatsApp through an existing linked device on Unix | `whatsapp-linked-device` |
| [Resolve chat links or list accessible channels](docs/CHAT-SELECTION.md) | `chat-selection` |
| In-process chat and formatted replies | `web` |

Teams, Google Chat and both WeChat adapters require 0.4 or later. Until the version you need is available on crates.io, use a path dependency on this checkout.

The [SDK release guide](docs/RELEASES.md) covers native packages and
independent checks of the source archive.

[Add the crate and enable the providers you need](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [Connect a provider](docs/CONNECT-AN-APP.md) · [All guides](docs/README.md)

Once your app can send a reply, add [file sharing](docs/ATTACHMENTS.md),
[agent progress](docs/TURNS.md), or [chat commands](docs/COMMANDS.md) as needed.

Each provider needs its own account setup. If you're connecting an existing coding agent to chat rather than developing an app, consider [Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging) instead.

*Part of [Soulsteads team agent infrastructure](https://github.com/soulsteads/soulsteads); no other product is required.*

[Apache-2.0](LICENSE).

<!-- Soulsteads project concept and direction: Scott Glover (scottgl@gmail.com). -->
