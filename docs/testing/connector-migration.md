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

## Provider transport and admission parity

The provider boundary preserves the checked behavior from Agent Messaging main
at `bde6cfa` and its earlier connector changes. Connector parses and verifies the
wire facts. The hosting application authorizes the operation and owns the
conversation, session, permission policy and retry state.

| Provider | Historical behavior checked | Current evidence |
| --- | --- | --- |
| Telegram | Non-consuming bot readiness (`8c020b3`), inline help and approvals (`7be8541`, `060f98d`), credential rotation (`16dfca9`) and preserved menu session binding (`b62e274`). | `telegram_host_wire`, `telegram_model_menu`, and the host's rotation and delivery fixtures. Room suggestions use only admitted events on the existing poller. |
| Slack | Socket Mode (`11e1bf1`), DM scope (`d140c2f`), private help and model controls (`8a289f3`, `5665cff`). | `slack_host` plus Messaging's native help, model and chat scope tests. The checked installation and private message receipt stay tied to the exact channel, thread and sender. |
| Discord | Workspace gateway (`c79a213`), scoped native help (`59b2971`) and private model menus (`5665cff`). | `discord_host` plus Messaging's native model and chat scope tests. The physical channel, including a thread channel, remains distinct from the parent and the command registration guild. |
| Matrix | Native room ingress and file labels (`d174913`, `0fa6333`) and host-controlled active-turn steering (`b1b96bd`). | Matrix gateway and SDK wire fixtures plus Messaging's ownership and thread tests. Native reactions carry a generic key and the exact target event. |
| Mattermost | Private native controls (`641d4df`) and the private callback boundary (`93a4062`). | Mattermost host wire and native control tests cover scoped replies, verified requests and distinct command, model and approval callbacks. |
| WhatsApp | Linked-device SDK and loopback fixtures (`4131422`, `2d00bf6`) plus grouped text output (`5b0bb0b`). | Linked-device tests reuse the existing SDK database and verify message provenance, quoted targets and live reaction scope. Business Cloud remains a separate transport. |

Messaging retains its historical group admission when `groupResponseMode` is
omitted. Explicit `mention` and `all` apply to Slack and Discord after the
host's room and sender checks. `mention` uses the provider's bot address. `all`
can respond only to events the installation receives. Slack needs the message
event subscriptions for the intended conversation types, and Discord needs
channel visibility and the Message Content intent for ordinary guild text.
Neither group setting authorizes a DM or another channel. See [chat selection](../CHAT-SELECTION.md)
for the limits of an inventory or link lookup.

## What still belongs to the integration suite

Keep the corresponding Agent Messaging integration tests for grouped notice
updates, lost acknowledgments, event correlation and turn settlement. Backend
cancellation, app authorization and Workspace session behavior remain app-level
checks.
