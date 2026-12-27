# Connector fixture migration

**[Chat Connector](../../README.md)**  /  [All guides](../README.md)

Use these focused Connector tests to verify presentation behavior independently
of Agent Messaging. They cover the first migrated fixture slice: tool status,
command-preview visibility and output visibility, derived from `ordinary_command_previews_are_literal_and_opt_out_keeps_status_on_real_wire`
and `hidden_command_title_does_not_leak_when_only_selected_output_is_sent` in
[Soulsteads Agent Messaging's shell activity fixtures](https://github.com/soulsteads/soulsteads-agent-messaging/blob/7f214f4345f27290d221a01f608ddff960a19751/tests/shell_activity_parity.rs)
(main commit `7f214f4345f27290d221a01f608ddff960a19751`).
The test data and assertions are adapted to this crate's public `ToolPreview` and
`Chat` API. No Agent Messaging dependency, ACP harness, external account, or
runner is needed.

## Run the focused tests

```sh
cargo test --locked --no-default-features --features formatting --test connector_tool_contract
cargo test --locked --no-default-features --features matrix --lib connector_tool_contract
```

| Check | Evidence |
| --- | --- |
| Formatter contract | Discord, Slack, Telegram, Mattermost and Matrix output and command visibility |
| Local Matrix HTTP fixture | Output-only notice and final reply target the same incoming event/thread, selected output appears in plain fallback, and no command or mentions leak |

The Matrix fixture checks actual JSON requests, not native client rendering.

## What still belongs to the integration suite

Keep the corresponding Agent Messaging tests until the integration switches
to this crate and the remaining coverage has a home. Grouped notice updates,
edit failure and lost acknowledgment behavior, event correlation, turn
settlement, and non-Matrix wire assertions are not covered by this slice.
Backend cancellation, app authorization, and Workspace session behavior belong
to the app's integration suite.
