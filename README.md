# Soulsteads Chat Connector

![Chat Connector — Build chat into your app.](assets/masthead.svg)

**[Try it](#try-it) · [Connect an app](docs/CONNECT-AN-APP.md) · [All guides](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

**Connect your Rust app to several chat platforms without writing a separate bot integration for each one.**

Handle a Telegram message and a Slack reply through the same Rust interface. Your app decides who can use it and what to say. The connector handles provider-specific messages, formatting, and routing the reply to the right conversation.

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

[Run the Telegram example](docs/RUST-QUICKSTART.md#try-it) to make a dedicated bot answer a private ping from one allowed user.

## Use it in your app

[Add the crate and enable the providers you need](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [Connect a provider](docs/CONNECT-AN-APP.md) · [All guides](docs/README.md)

This is a library, not a hosted bot or agent runtime. Each provider still needs its own account setup, and your app owns hosting and action permissions.

[Apache-2.0](LICENSE).
