# Soulsteads Chat Connector developer docs

**[Chat Connector](../README.md)**  /  [Start here](../README.md#try-it)

Soulsteads Chat Connector is a Rust library for connecting your app to chat platforms. Your app
owns credentials, decides who can use the bot, and runs the agent or business logic.
The crate handles provider traffic and formats replies for the originating chat.

**Start here:** [Connect a Rust app](CONNECT-AN-APP.md) shows how to add the
dependency and run a complete reply flow without a provider account.

## API guides

| I want to… | Read |
| --- | --- |
| Receive an event and reply in its original chat | [Connect a Rust app](CONNECT-AN-APP.md) |
| Stream an agent reply and show tool activity | [Agent turns](TURNS.md), [formatting](FORMATTING.md), [typing](TYPING.md) |
| Accept images and send files back | [Attachments](ATTACHMENTS.md) |
| Allow only specific people, rooms, threads, or actions | [Access policy](ACCESS.md) |
| Select a room from a pasted chat link | [Chat selection](CHAT-SELECTION.md) |
| Define slash commands and expose them where supported | [Commands](COMMANDS.md) |
| Embed chat in an existing web app | [Web provider API](WEB.md) |
| Handle retries, gaps, or work that outlives a request | [Running a connector](OPERATING.md), [deferred Telegram replies](DEFERRED.md) |
| Test without real credentials, then check a real client | [Test harness](TEST-HARNESS.md), [client-fidelity testing](testing/client-fidelity.md) |

## Provider setup

[Telegram](TELEGRAM.md) · [Slack](SLACK.md) · [Discord](DISCORD.md) ·
[Mattermost](MATTERMOST.md) · [Matrix](MATRIX.md) ·
[WhatsApp Business](WHATSAPP.md) · [Web chat](WEB.md)

### Optional native integrations

- [Matrix SDK gateway, encryption and plaintext session restoration](MATRIX-NATIVE.md)
- [WhatsApp linked devices on Unix](WHATSAPP-LINKED-DEVICE.md)

These features require explicit opt-in. Test delivery and account permissions
on your own provider before deploying.

## Rust API reference

Read the [crate guide](../CRATE-README.md), browse [docs.rs](https://docs.rs/soulsteads-chat-connector)
or build the reference locally.

```sh
cargo doc --locked --all-features --no-deps --open
```

Open `target/doc/soulsteads_chat_connector/index.html` if your browser doesn't launch.

## Releases

- [Install the SDK or native developer tools](RELEASES.md)
- [Prepare, publish and verify a crate](PUBLISHING.md)
- [Check the two 0.3.0 source archives](REGISTRY-PUBLISH.md)
