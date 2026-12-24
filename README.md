# Soulsteads Chat Connector

![Chat Connector — Build chat into your app.](assets/masthead.svg)

**[Try it](#try-it) · [Connect an app](docs/CONNECT-AN-APP.md) · [All guides](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

**Bring a team’s agent workflow to multiple chat platforms with one Rust integration layer.**

Use the same app code to answer a question in Slack, Telegram, or Discord.
Chat Connector handles how each platform receives messages, formats replies,
and finds the right conversation. Your app decides who can ask, what to say,
and what actions are allowed. It works without an agent or another Soulsteads
product.

For example, expose the same project status or help workflow in Slack and Discord while retaining the original conversation and your app's own access rules. Chat Connector is a library for developers, not a standalone hosted bot; for existing coding agents, consider [Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging) instead.

*Part of [Soulsteads team agent infrastructure](https://github.com/soulsteads/soulsteads); no other product is required.*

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

## Try it

See typing, tool updates, and formatted replies in the [local web-provider test bench](docs/TEST-HARNESS.md). It runs against a deterministic test agent and is not a standalone chat app.

[![Desktop browser test bench showing a completed tool step, a formatted reply, and the checks passed by the provider](assets/web-provider-test-bench.webp)](assets/web-provider-test-bench.webp)

[Run the Telegram example](docs/RUST-QUICKSTART.md#try-it) to make a dedicated bot answer a private ping from one allowed user.

## Use it in your app

See the [SDK and developer fixture release guide](docs/RELEASES.md) for
native packages and the standalone Cargo source archive.

[Add the crate and enable the providers you need](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [Connect a provider](docs/CONNECT-AN-APP.md) · [All guides](docs/README.md)

Once your app can send a reply, add [file sharing](docs/ATTACHMENTS.md),
[agent progress](docs/TURNS.md), or [chat commands](docs/COMMANDS.md) as needed.

This is a library, not a hosted bot or agent runtime. Each provider still needs its own account setup, and your app owns hosting and action permissions.

[Apache-2.0](LICENSE).
