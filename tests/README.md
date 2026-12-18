# Tests

**[Chat Connector](../README.md)**  /  [All guides](../docs/README.md)

- `unit/`: Unit tests grouped by the source modules they cover. The matching
  module under `src/` includes the test file only in test builds. Unit tests can
  exercise private behavior without expanding the public API.
- Top-level Rust files: Cargo integration tests. These use the public library
  API, including the shared contract tests across chat providers.
- `connector_fixtures/`: Shared connector contract fixtures.
- `agent_harness_stdio.py` and `web_browser.py`: Harness and browser smoke tests.

Run the Rust suite from the repository root:

```sh
cargo test --locked --all-features --all-targets
```

When editing a provider, you can also run its tests with only its feature on,
for example `cargo test --locked --no-default-features --features discord`.
