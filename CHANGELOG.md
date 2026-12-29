# Changelog

## 0.3.0

- Move the host transports, scoped replies, activity formatting and native
  menu wire formats used by Agent Messaging into the standalone SDK. Hosts
  retain control over sessions, approved senders, tool decisions and storage.
- Add Slack Socket Mode, Matrix gateway support with separately enabled
  encryption, and linked-device WhatsApp delivery, quotes and reactions.
  Keep the existing Matrix REST and WhatsApp Business adapters available.
- Add the optional `chat-selection` API for read-only chat lookup, invite
  resolution and bounded discovery. Return an explicit error when a link
  cannot identify one chat or the provider cannot list conversations.
- Verify Slack thread links against the Web API before running a command.
  Resolve Mattermost direct conversation links without granting team access.
  Cancel and drain linked-device callbacks before reporting shutdown.
- Qualify the default crate, individual provider features and the combined
  host APIs in independent consumers of the Cargo archive.
- Publish [the Rust SDK](https://crates.io/crates/soulsteads-chat-connector/0.3.0)
  with a [runnable guide](CRATE-README.md) shared by crates.io and rustdoc.
  The [GitHub release](docs/RELEASES.md) also provides native developer tools.

## 0.2.1

- Add an explicit, read-only Telegram polling readiness check that verifies the
  configured bot identity and detects an active webhook without consuming updates.
  Limit each probe response to 32 KiB, with eight-second request and ten-second
  total deadlines. Existing constructors and polling behavior stay unchanged.
- Document the existing Slack attachment delivery contract and verify failed,
  ambiguous and context-scoped uploads with local wire fixtures.
- Add the optional [`matrix-native`](docs/MATRIX-NATIVE.md) plaintext session
  preview for an approved homeserver and verified user/device identity, with a
  dedicated private SQLite store. It restores sessions only; it does not sync,
  join, send or receive messages. Encrypted sessions and automatic key recovery
  are not supported. The existing Matrix REST adapter is unchanged.
- Add the optional [`whatsapp-linked-device`](docs/WHATSAPP-LINKED-DEVICE.md)
  lifecycle foundation with host-selected private SQLite state, an explicit run
  and stop, private pairing QR events, and SDK-reported connection/login health.
  It is not a complete personal WhatsApp adapter: incoming messages, replies,
  uploads and application access policy remain follow-ups. The existing Business
  Cloud API adapter is unchanged.
- Both native previews are disabled by default. Account-free fixtures cover
  local storage and protocol/lifecycle boundaries, not a live account login or
  message delivery. Neither preview changes Agent Messaging's existing encrypted
  Matrix sessions or WhatsApp self-chat behavior; do not substitute these
  incomplete APIs for those integrations.
- Prepare the SDK for versioned crates.io distribution while retaining the
  standalone source crate and native developer fixture release workflow.

## 0.2.0

- Package the existing loopback WebChat and approval developer fixtures on
  Linux and macOS for x86-64 and ARM64, with Debian packages for both Linux targets.
- Include the standalone Cargo source crate, dependency notices and one release
  checksum manifest. Verify the SDK in a separate default-feature-free caller.
- Give the native fixture commands help and version output. Workspace and
  provider features remain opt-in.
