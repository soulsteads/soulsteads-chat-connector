# Format outbound replies

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Keep agent replies readable on each chat app, without sending raw Markdown to
clients that use a different syntax.

## Pick the output you want

| API | Result |
| --- | --- |
| `Reply::reply` | Existing plain-text reply path |
| `Chat::respond(&message, agent_text)` | Translate Markdown and use provider-default routing |
| `Chat::respond_in_context(&message, agent_text)` | Translate Markdown and keep the original main chat or thread |
| `format::render(message.provider(), agent_text)` | Preview the formatted text without sending anything |

## What is formatted

The formatter handles emphasis, code, headings, lists and HTTP(S) links. It
keeps raw HTML and native mention tokens literal, filters unsafe link schemes, and applies
the destination's syntax. Matrix also gets a plain fallback. Heading and table
layouts are simplified on narrow chat clients; this is not an arbitrary HTML
renderer. `format::render` does not change provider length limits, add automatic
splitting, or grant the sender permission to invoke tools. Preserve the
connector's own mention and link-preview settings.

## Migrate a host-managed reply path

Hosts that already send their own provider requests can prepare the same wire
text as Agent Messaging before invoking a Connector API. These helpers
prepare text only. The host selects the recipient and thread, decides which
fallbacks are safe after an explicit refusal, and checks delivery receipts.

| Existing host preparation | Connector API |
| --- | --- |
| Telegram reply Markdown and long-message splitting | `telegram::prepare_host_reply` returns ordered chunks with plain text and optional Telegram HTML. It budgets visible text and raw markup separately, preserves code and graphemes where they fit, and supplies plain text for an overlong markup wrapper. |
| Telegram tool status and output | `telegram::BotActivity::literal`, `page`, or `group` builds text and entities from display fields the host already approved. Call `chunks` for long pages and output. Pass each chunk's entities to `BotTextFormat::Entities`; the Bot API encoder converts byte ranges to UTF-16 offsets. |
| Slack and Discord ordinary reply chunks | `slack::split_host_reply` and `discord::split_host_reply` preserve fenced code and links that fit in one message. Slack splits before converting to mrkdwn and escaping literal text. Hosts with their own UTF-16 budget can use `format::split_markdown`. |
| Plain body of a Matrix reply | `matrix::strip_rich_reply_fallback` removes the compatibility quote only when the caller has both a rich fallback and an explicit reply relation. |

For Telegram, send the optional HTML when present and keep the same chunk's
plain text available for an explicit formatting rejection. A missing reply
target and a missing acknowledgement are separate delivery outcomes. Handle
them in the host's existing routing and receipt flow.

## Show tool progress without exposing logs

Use `format::ToolKind::from_name` and `format::tool_activity` for bounded,
human-readable tool status with the same semantic icons as Agent Messaging
(for example, 💻 Terminal — running, 📖 Read — completed, or 🔧 Edit — failed).
These helpers do not include command text, arguments, file paths, or output.
They don't run tools or require Agent Messaging or ACP.

For console calls, use `Chat::show_tool` with a `ToolPreview` whose
`command` is the literal command. It is rendered as code, without treating
arguments as a second Markdown message. `output` is a separate explicit
opt-in and must be filtered by the caller before use. Avoid sending secrets
in any field. Unrepresentable native code delimiters are neutralized; the
plain fallback retains the command text after control-character sanitization.
