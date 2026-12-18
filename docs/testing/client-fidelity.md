# Which chat tests count as real-client QA?

**[Chat Connector](../../README.md)**  /  [All guides](../README.md)

Run the [offline ACP agent](../TEST-HARNESS.md) behind a connector so every
client sees the same scripted inputs. Use these distinct labels in test
reports:

- **Wire contract:** Does the connector accept the provider event and send
  the right text, thread, attachment bytes, or acknowledgment? Loopback
  HTTP/WebSocket fixtures run without accounts.
- **Preview:** Does a provider-specific renderer or layout tool show the
  expected shape? Useful feedback, not proof of official client behavior.
- **Real client:** Does the running client render the message and let the
  user complete the interaction on the intended chat or thread? Record the
  actual client version, viewport, scenario, and a screenshot for visual
  assertions.

| Chat surface | Highest-fidelity practical setup | What to use in regular CI |
| --- | --- | --- |
| Web provider | Example-only browser test bench on Chromium; for shipped UI, a separate disposable instance of actual Agent Messaging Workspace | Chromium at narrow and desktop widths; API and isolation tests |
| Matrix | Disposable [Synapse](https://github.com/element-hq/synapse) plus official [Element Web](https://github.com/element-hq/element-web); this is evidence for Element, not every Matrix client | Signed-in local client qualification when practical; routing and file fixtures for every change |
| Mattermost | [Official local preview](https://docs.mattermost.com/deployment-guide/quick-start-evaluation/docker-preview) or a supported disposable server with its native web client | Real server smoke when available; scripted WebSocket and HTTP fixtures otherwise |
| Slack | [Slack developer sandbox](https://docs.slack.dev/tools/developer-sandboxes/) with its actual web client; [Block Kit Builder](https://docs.slack.dev/tools/#block-kit-and-block-kit-builder) previews layouts only | Signed Events/Web API fixtures and payload snapshots; keep team and thread checks |
| Discord | Install a dedicated bot in a private [Discord test server](https://docs.discord.com/developers/quick-start/getting-started#installing-your-app) and use the official client | Gateway and REST fixtures. A third-party preview or [API reimplementation](https://github.com/spacebarchat/server) does not certify rendering |
| Telegram | A dedicated test bot and official client; [Telegram's test environment](https://core.telegram.org/bots/features/#testing-your-bot) requires separately provisioned test accounts | Bot API fixtures for edits/topics/uploads, plus [TDLib entity parsing](https://core.telegram.org/tdlib/docs/classtd_1_1td__api_1_1parse_text_entities.html) as an offline formatting oracle. It does not render the client |
| WhatsApp Business | [Meta's Cloud API test sender](https://developers.facebook.com/documentation/business-messaging/whatsapp/get-started#step-3-send-and-receive-messages) and a designated receiving account in the actual client | Signed webhook and media fixtures; validate wire schemas with [Meta OpenAPI](https://github.com/meta/openapi). Neither renders the native client |

## Suggested acceptance cases

Run a top-level and a thread event independently where the app has native
threads. Check Markdown and underscore-containing identifiers, long replies,
in-place tool status updates, typing start/stop, allowed/denied actions,
duplicate suppression, and attachment round trips. For files, compare the
received bytes as well as what the user sees. For approvals and cancellation,
qualify only providers and host configurations that expose those controls.
Capture the wire result next to screenshots on differences: a missing format
field is not a client layout bug.

Keep the account-free suite as the PR gate. Reserve hosted Slack, Discord,
Telegram, and WhatsApp smoke runs for explicitly designated test chats and
test bots. Contexts should be disposable, synthetic input only, and tokens
must stay out of screenshots, recordings, and logs.
