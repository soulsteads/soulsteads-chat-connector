# Register slash commands

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Let users discover the commands your app supports and route each recognized
command to the right handler. Define operations once in a `CommandCatalog`; use
the same catalog for a web picker, native command registration, or an explicitly
enabled text fallback. The catalog itself does not publish or run commands.

## Define and validate a catalog

This runnable Rust example registers metadata for one operation, then checks
that `/reasoning high` resolves to that operation and leaves `high` as an argument.
No account, provider network call, or command execution is involved.

```rust
use soulsteads_chat_connector::commands::{CommandCatalog, CommandSpec, ParsedCommand};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let entries = [CommandSpec {
        name: "reasoning",
        description: "Choose a reasoning effort",
    }];
    let commands = CommandCatalog::new(&entries)?;
    assert!(matches!(
        commands.parse("/reasoning high", None),
        ParsedCommand::Matched(call)
            if call.command.name == "reasoning" && call.arguments == "high"
    ));
    Ok(())
}
```

Names use lowercase ASCII letters, digits, or underscores, with a maximum
of 32 bytes. Descriptions must be nonblank, single-line, and at most 100
UTF-16 units. The catalog rejects duplicates and more than 100 entries.
These are shared catalog limits, not a guarantee that a provider accepts
every registration: bot configuration, command scope, and collisions remain
provider-specific. See the [Telegram Bot Command API](https://core.telegram.org/bots/api#botcommand)
and [Discord application command API](https://docs.discord.com/developers/interactions/application-commands)
for the separate native contracts.

## Admit a command before dispatching it

- **Native events:** authenticate the provider event first, then resolve the
  exact command name with `get`. Use the native structured arguments rather
  than rebuilding a slash string. Register only explicitly configured
  commands; registration is discovery, not permission to run them.
- **Text fallback:** use `admit_text` only where the installation enables that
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

Mattermost also supports [buttons and static list pickers](MATTERMOST.md#buttons-and-static-list-pickers)
on an existing prompt in the exact allowed context.

Discord supports [native guild slash commands](DISCORD.md#native-slash-commands)
through its Gateway. Slack supports [signed HTTPS slash commands](SLACK.md#native-slash-commands)
and optional [Socket Mode slash commands](SLACK.md#native-slash-commands-in-socket-mode).
Slack classic slash commands cannot be used in threads. The table below
describes platform capabilities separately from shipped adapter support.

## Platform capabilities and fallbacks

Slash discovery in the composer and interactive choices in a message are
independent. These are **platform capabilities and integration targets**,
not a list of shipped adapters.

| Provider | Native slash discovery | In-message choices |
| --- | --- | --- |
| Telegram | [Scoped bot command menu](https://core.telegram.org/bots/api#setmycommands) | [Inline keyboard and callbacks](https://core.telegram.org/bots/api#inlinekeyboardmarkup) |
| Mattermost | [Custom slash commands](https://docs.mattermost.com/developers/integrate/slash-commands/custom) | [Buttons and static menus](https://docs.mattermost.com/developers/integrate/plugins/interactive-messages) |
| Discord | [Application commands](https://docs.discord.com/developers/interactions/application-commands) | [Buttons and string selects](https://docs.discord.com/developers/components/reference) |
| Slack | [App slash commands](https://docs.slack.dev/interactivity/implementing-slash-commands/), not in threads | [Block Kit](https://docs.slack.dev/reference/block-kit/) buttons and selects |
| Matrix | No portable bot slash registry | [Reactions](https://spec.matrix.org/latest/client-server-api/#annotations) on a specific prompt; polls and widgets depend on the client |
| WhatsApp Business | No bot slash registry | [Interactive lists](https://developers.facebook.com/documentation/business-messaging/whatsapp/messages/interactive-list-messages/) and reply buttons where permitted |
| Microsoft Teams | [Manifest-declared slash commands](https://learn.microsoft.com/en-us/microsoftteams/platform/bots/how-to/create-a-bot-commands-menu) | Adaptive Cards; [targeted replies](https://learn.microsoft.com/en-us/microsoftteams/platform/agents-in-teams/targeted-messages) must stay private |

### Slash commands sent as an ordinary message

When native registration is unavailable or disabled, an installation can
enable `/command arguments` as a plain chat message. Pass the authenticated
provider `Message` and the installation access policy to
`CommandCatalog::admit_text`, then use the same handler as for native
invocations. The helper checks the current command grant for the exact
sender and conversation context. Unknown, quoted, or differently targeted commands must not
invoke it. A text command is not proof of native origin or approval.

This only works when the client sends the text. If it intercepts the leading
slash, use its send-as-text option where available or offer a supported
in-message choice. Don't claim literal slash fallback on a client without
verifying that the message reaches the connector.

### Qualify client behavior

Test discovery and plain-text invocation independently, along with selecting
a choice. Check the expected sender, an unauthorized sender, a wrong room or
thread, and expired or repeated selections. Confirm the reply stays on the
same surface. For private commands, confirm nothing appears in shared chat.
A payload fixture, a rendered client, and an actual delivered click are
different kinds of evidence.
