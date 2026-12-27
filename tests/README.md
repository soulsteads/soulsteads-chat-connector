# Tests

**[Chat Connector](../README.md)**  /  [All guides](../docs/README.md)

Use the account-free suite to test provider behavior without contacting a
third-party service. Choose the test level that matches the change.

| Where | What it checks |
| --- | --- |
| `unit/` | Module-specific private behavior, included by its matching source module only in test builds |
| Top-level Rust files | Public API and shared connector contracts |
| `connector_fixtures/` | Shared contract fixture data |
| `agent_harness_stdio.py` | Offline ACP harness behavior |
| `web_browser.py`, `web_approval_browser.py` | Loopback browser rendering and approval interaction checks |

## Run Rust tests

From the repository root:

```sh
cargo test --locked --all-features --all-targets
```

When editing a provider, you can also run its tests with only its feature on,
for example `cargo test --locked --no-default-features --features discord`.

## Run browser or harness checks

Follow the [offline harness guide](../docs/TEST-HARNESS.md) and
[Web provider verification](../docs/WEB.md#provider-verification) for executable
fixtures and Python/Chromium commands. These checks do not establish official
chat client fidelity; see [what counts as real-client QA](../docs/testing/client-fidelity.md)
before reporting a result.
