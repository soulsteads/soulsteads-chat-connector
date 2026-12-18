# Format outbound replies

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Soulsteads Chat Connector's normal `Reply::reply` uses the existing plain-text path.
Call `Chat::respond(&message, agent_text)` to translate Markdown automatically.
For a preview without sending, use `format::render(message.provider(), agent_text)`.

The formatter handles emphasis, code, headings, lists and HTTP(S) links. It
keeps raw HTML and native mention tokens literal, filters unsafe link schemes, and applies
the destination's syntax. Matrix also gets a plain fallback. Heading and table
layouts are simplified on narrow chat clients; this is not an arbitrary HTML
renderer. Formatting does not change provider length limits, add automatic
splitting, or grant the sender permission to invoke tools. Preserve the
connector's own mention and link-preview settings.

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
