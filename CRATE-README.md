# Soulsteads Chat Connector

Use one Rust interface to receive messages and reply in Telegram, Slack,
Discord, Mattermost, Matrix, WhatsApp, or your own web chat. The connector
keeps track of where each message arrived so replies go back to the right
conversation.

Your app manages credentials, decides who may send commands, and tracks
which messages it has already handled. The default build contains the shared
types and command parser. Enable a feature for each network you use.

## Parse your first command

Add this dependency to your `Cargo.toml`.

```toml
[dependencies]
soulsteads-chat-connector = { version = "0.3.0", default-features = false }
```

Paste this into `src/main.rs` and run `cargo run`. The example matches a command
locally without connecting to a chat service. Cargo may need to download
dependencies the first time.

```rust
use soulsteads_chat_connector::commands::{
    CommandCatalog, CommandSpec, ParsedCommand,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let commands = [CommandSpec {
        name: "status",
        description: "Show the status of a task",
    }];
    let catalog = CommandCatalog::new(&commands)?;

    if let ParsedCommand::Matched(invocation) = catalog.parse("/status build", None) {
        println!("{}: {}", invocation.command.name, invocation.arguments);
    }
    Ok(())
}
```

The output is `status: build`. Before running a command, verify the sender
and check that they can use it in the current conversation.

## Connect a chat app

To add Telegram, replace the dependency above with the following entry.

```toml
[dependencies]
soulsteads-chat-connector = { version = "0.3.0", default-features = false, features = ["telegram"] }
```

| App | Cargo feature | Setup guide |
| --- | --- | --- |
| Telegram | `telegram` | [Telegram](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/docs/TELEGRAM.md) |
| Slack | `slack` | [Slack](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/docs/SLACK.md) |
| Discord | `discord` | [Discord](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/docs/DISCORD.md) |
| Mattermost | `mattermost` | [Mattermost](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/docs/MATTERMOST.md) |
| Matrix | `matrix` | [Matrix](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/docs/MATRIX.md) |
| WhatsApp Business | `whatsapp` | [WhatsApp](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/docs/WHATSAPP.md) |

The [Telegram example](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/examples/telegram.rs) shows how to poll for messages and reply to a private `ping` from a single allowed user.

Provider features expose the shared `Message`, `Chat`, and reply interfaces.
Supported receiving methods, threads, attachments, and formatting vary by
provider. Each integration needs its own account configuration and permissions.
Do not put access tokens in source code or `Cargo.toml`.

Use these optional features for specific tasks.

- `slack-socket-mode` for Slack Socket Mode.
- `matrix-native-gateway` for the Matrix SDK gateway. Add
  `matrix-native-encryption` explicitly for end-to-end encryption.
- `matrix-native` for the separate plaintext session-restoration API on Unix.
  That API is unavailable when `matrix-native-encryption` is enabled.
- `whatsapp-linked-device` for a linked-device integration on Unix.
- `web` for an in-process web chat provider, `chat-selection` for supported
  chat discovery, and `formatting` for provider-aware formatting.
- `acp` for agent turn integration, `matrix-typing` for Matrix typing, and
  `bot-http` or `websocket` for the corresponding shared transport APIs.

Use the `matrix` REST provider for unencrypted rooms. Test the permissions
and delivery settings you need with a private conversation first.

## Learn more

- [Connect an app, including an in-process reply example](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/docs/CONNECT-AN-APP.md)
- [All developer guides](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/docs/README.md)
- [Matrix SDK modes and encryption](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/docs/MATRIX-NATIVE.md)
- [WhatsApp linked-device setup](https://github.com/soulsteads/soulsteads-chat-connector/blob/v0.3.0/docs/WHATSAPP-LINKED-DEVICE.md)
- [API reference for 0.3.0](https://docs.rs/soulsteads-chat-connector/0.3.0/soulsteads_chat_connector/)

Licensed under Apache-2.0.
