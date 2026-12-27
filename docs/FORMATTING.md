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
renderer. Formatting does not change provider length limits, add automatic
splitting, or grant the sender permission to invoke tools. Preserve the
connector's own mention and link-preview settings.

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
