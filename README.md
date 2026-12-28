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

**Linux compatibility:** Ubuntu x86-64 and ARM64 passed the v0.2.1 native package smoke tests. Arch x86-64 passed the v0.2.0 suite installer; the v0.2.1 Linux executables also reported their versions on Arch. Omarchy is expected to work with the same prerequisites (glibc 2.34+, Bash, curl, tar, coreutils and CA certificates), but was not tested separately. The suite command installs the local developer fixtures only, using its stable pinned release; it does not start services or publish a crate.

```bash
curl -fsSL https://raw.githubusercontent.com/soulsteads/soulsteads/main/install.sh | bash -s -- chat-connector
```

## Provider setup

| Chat app | Receive | Reply | Setup |
| --- | --- | --- | --- |
| Telegram | Bot API polling | Original message and forum topic | [Telegram](docs/TELEGRAM.md) |
| Slack | Signed Events API webhook | Original thread, or a new thread on the original message | [Slack](docs/SLACK.md) |
| Discord | Bot Gateway | Original message in its channel or thread | [Discord](docs/DISCORD.md) |
| Mattermost | Bot WebSocket | Original channel and thread | [Mattermost](docs/MATTERMOST.md) |
| Matrix | Incremental sync in joined, unencrypted rooms | Original event and thread | [Matrix](docs/MATRIX.md) |
| WhatsApp | Signed Business Cloud API webhook | Quoted reply to the original one-to-one contact | [WhatsApp Business](docs/WHATSAPP.md) |
| Web chat | Optional in-process provider API | Original app-owned room or thread | [Web chat](docs/WEB.md) |

## Use it in your app

See the [SDK and developer fixture release guide](docs/RELEASES.md) for
native packages and the standalone Cargo source archive.

[Add the crate and enable the providers you need](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [Connect a provider](docs/CONNECT-AN-APP.md) · [All guides](docs/README.md)

Once your app can send a reply, add [file sharing](docs/ATTACHMENTS.md),
[agent progress](docs/TURNS.md), or [chat commands](docs/COMMANDS.md) as needed.

Each provider needs its own account setup. If you're connecting an existing coding agent to chat rather than developing an app, consider [Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging) instead.

*Part of [Soulsteads team agent infrastructure](https://github.com/soulsteads/soulsteads); no other product is required.*

[Apache-2.0](LICENSE).

<!-- Soulsteads project concept and direction: Scott Glover (scottgl@gmail.com). -->
