# Register slash commands

Define the supported operations once in a `CommandCatalog`. A host such as
Agent Messaging can use the same definitions for a web command picker and
for its native command registrations. The catalog does not make API calls
or publish commands on an installation's behalf.

```rust
use soulsteads_chat::commands::{CommandCatalog, CommandSpec, ParsedCommand};

let entries = [CommandSpec {
    name: "reasoning",
    description: "Choose a reasoning effort",
}];
let commands = CommandCatalog::new(&entries)?;
assert!(matches!(
    commands.parse("/reasoning high", None),
    ParsedCommand::Matched(call) if call.command.name == "reasoning" && call.arguments == "high"
));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Names use lowercase ASCII letters, digits, or underscores, with a maximum
of 32 bytes. Descriptions must be nonblank, single-line, and at most 100
UTF-16 units. The catalog rejects duplicates and more than 100 entries.
These are shared catalog limits, not a guarantee that a provider accepts
every registration: bot configuration, command scope, and collisions remain
provider-specific. See the [Telegram Bot Command API](https://core.telegram.org/bots/api#botcommand)
and [Discord application command API](https://docs.discord.com/developers/interactions/application-commands)
for the separate native contracts.

- **Native events:** authenticate the provider event first, then resolve the
  exact command name with `get`. Use the native structured arguments rather
  than rebuilding a slash string. Register only explicitly configured
  commands; registration is discovery, not permission to run them.
- **Text fallback:** use `parse` only where the installation enables that
  fallback. It scans an exact leading slash, not lines in quoted text or
  code, and accepts only registered names. For Telegram's
  `/name@bot_username`, pass the trusted configured username without the
  leading at sign; it matches the username case-insensitively.
- **Permission and choices:** check the actor, room and thread, and command
  permission before running the handler. For a later choice such as
  reasoning effort, bind the interaction to the original installation,
  actor, conversation, and pending menu. A numbered reply or reaction is
  neither a trusted command nor an approval by itself.

Ignore unknown and differently targeted commands or show provider-appropriate
help; never dispatch them as if they matched a registration. Plain-text
fallback, native registration, and follow-up selection are separate host
choices. This module does not add a native listener or a menu renderer.

## Native menu support

Telegram supports `Telegram::register_commands(&catalog, scope)`.
Choose `TelegramCommandScope::Chat(configured_chat_id)` to replace the menu
in a single operator-configured chat, or explicitly choose
`AllPrivateChats` for that bot. Registration never runs automatically or
changes who is allowed to use a command. Parse the returned command text
and check [command permissions](ACCESS.md) before invoking a handler.

For the host web composer, expose `entries()` through your existing UI
route; this crate does not ship a chat server. Use the same catalog to
recognize the submitted command. Keep the reasoning settings and their
available values in the agent/host, not in the connector.

Mattermost custom slash commands can be admitted through the host's HTTPS
callback using [`MattermostSlashCommand`](MATTERMOST.md#native-slash-commands).
The host explicitly registers the menu in Mattermost. A verified callback
uses the shared catalog and the same channel, actor, and thread rules.

Mattermost also supports [buttons and static list pickers](MATTERMOST.md#buttons-and-static-list-pickers) on an existing prompt in the exact allowed context.

Discord supports a no-options native slash command in an explicitly configured guild. Slack uses signed Block Kit controls in the host's allowed channel or thread, not native slash callbacks. See [cross-chat qualification](testing/cross-chat-controls.md) for current provider evidence.
Slack's classic [slash commands](https://docs.slack.dev/interactivity/implementing-slash-commands/)
cannot be used in threads. WhatsApp Business and Matrix are not native
registrations in this crate; a host can opt into admitted text commands
where the client delivers them to the connector.
