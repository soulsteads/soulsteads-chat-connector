# Connector fixture migration

**[Chat Connector](../../README.md)**  /  [All guides](../README.md)

First slice: tool status, command-preview visibility, and output visibility,
derived from `ordinary_command_previews_are_literal_and_opt_out_keeps_status_on_real_wire`
and `hidden_command_title_does_not_leak_when_only_selected_output_is_sent` in
[Soulsteads Agent Messaging's shell activity fixtures](https://github.com/soulsteads/soulsteads-agent-messaging/blob/7f214f4345f27290d221a01f608ddff960a19751/tests/shell_activity_parity.rs)
(main commit `7f214f4345f27290d221a01f608ddff960a19751`).
The test data and assertions are adapted to this crate's public `ToolPreview` and
`Chat` API. No Agent Messaging dependency, ACP harness, external account, or
runner is needed.

```sh
cargo test --locked --no-default-features --features formatting --test connector_tool_contract
cargo test --locked --no-default-features --features matrix --lib connector_tool_contract
```

The first command tests the formatter for Discord, Slack, Telegram, Mattermost,
and Matrix. The second runs a local Matrix HTTP fixture, checking that an
output-only tool notice and final reply target the same incoming event/thread,
with no leaked command, selected output in the plain fallback, and no mentions. The fixture
checks actual JSON requests, not native client rendering.

Keep the corresponding Agent Messaging tests until the integration switches
to this crate and the remaining coverage has a home. Grouped notice updates,
edit failure and lost acknowledgment behavior, event correlation, turn
settlement, and non-Matrix wire assertions are not covered by this slice.
Backend cancellation, app authorization, and Workspace session behavior belong
to the app's integration suite.
