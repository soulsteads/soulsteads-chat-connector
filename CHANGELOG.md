# Changelog

## 0.2.1

- Add an explicit, read-only Telegram polling readiness check that verifies the
  configured bot identity and detects an active webhook without consuming updates.
  Limit each probe response to 32 KiB, with eight-second request and ten-second
  total deadlines. Existing constructors and polling behavior stay unchanged.
- Document the existing Slack attachment delivery contract and verify failed,
  ambiguous and context-scoped uploads with local wire fixtures.
- Prepare the SDK for versioned crates.io distribution while retaining the
  standalone source crate and native developer fixture release workflow.

## 0.2.0

- Package the existing loopback WebChat and approval developer fixtures on
  Linux and macOS for x86-64 and ARM64, with Debian packages for both Linux targets.
- Include the standalone Cargo source crate, dependency notices and one release
  checksum manifest. Verify the SDK in a separate default-feature-free caller.
- Give the native fixture commands help and version output. Workspace and
  provider features remain opt-in.
