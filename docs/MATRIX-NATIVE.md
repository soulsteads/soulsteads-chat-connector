# Native Matrix SDK modes

**[Chat Connector](../README.md)** / [All guides](README.md)

Cargo combines features across consumers of the same crate version. In a
build with `matrix-native-encryption`, use the gateway API. The plaintext
`NativeMatrixSession` and `RestoreSession` exports are intentionally absent
in that build, including the all-features API reference. Keep a dedicated
plaintext restoration client in a separate build if you need both modes.

## Dedicated plaintext session restoration

Use the optional `matrix-native` Cargo feature on Linux or macOS to build
against the maintained Matrix SDK (0.19.1), without importing SDK-specific
session types into your application. This is a **plaintext session-restoration
preview**, not a full native chat adapter. The existing `matrix` raw REST
provider and its explicitly unencrypted-room contract are unchanged.

The caller supplies an already-approved HTTPS homeserver, an access token, the
expected user and device identifiers, and a dedicated, owner-owned physical
directory with owner-only permissions. The directory must already exist. The
connector resolves the token's real identity using the SDK's typed Matrix
protocol before opening the SQLite state store.

```rust,no_run
use std::path::Path;
use soulsteads_chat_connector::{Error, matrix_native::{NativeMatrixSession, RestoreSession}};

async fn restore_native(
    approved_home: &str,
    token: &str,
    user: &str,
    device: &str,
    state: &Path,
) -> Result<NativeMatrixSession, Error> {
    NativeMatrixSession::restore(RestoreSession {
        homeserver: approved_home,
        access_token: token,
        expected_user_id: user,
        expected_device_id: device,
        private_state: state,
        require_encryption: false,
    }).await
}
```

The state directory is dedicated to one host, user and device: a non-secret
identity digest protects against accidental reuse. Legacy stores, unexpected
files, linked files and unowned or public directories are refused. Every physical
ancestor must be owned by root or the effective user and must not permit group
or other writes. Root-owned sticky shared temporary directories are the sole
exception: the next component must also satisfy the ownership and mode checks.
Use the canonical physical pathname, including on macOS where temporary paths
may be symlink aliases. The checks run before network activity and again before
SQLite opens state. The host must keep exclusive control of that path throughout
use. The checks inspect Unix ownership and mode bits; the host must also ensure
that ACLs, filesystem mounts and other processes do not grant unrelated users
write access. This is not protection against root or another process with the
same UID. The connector does not look for saved tokens, create directories,
change permissions, persist
credentials, or migrate an existing application store.

This preview does not log in with a password, fall back to another account,
discover a server, or follow redirects. It does not sync, join, send, receive,
publish keys, change account settings, or interact with agent sessions.

**Encryption is not part of this preview.** An encryption requirement is
rejected before networking or state creation. The native SDK cannot be
compiled with its E2EE feature unified by a second dependency in the same
build: such a build is deliberately rejected at compile time, since the SDK's
encrypted session restoration can start automatic recovery/backup work. Do not use the plaintext restore API for an encrypted Messaging installation.
The host gateway mode below preserves the separate SDK-backed chat path.

In a repository checkout, the compile-only fixture in
`scripts/check-matrix-native-encryption-guard.sh`
asserts that unifying SDK encryption in a second dependency fails at the intended
static guard, not an unrelated build error. It never starts the consumer.

Account-free tests exercise the SDK protocol and real SQLite store locally;
they do not establish compatibility with live servers or official clients.

## Host-managed gateway

`matrix-native-gateway` exposes the SDK-backed host API for identity, login,
sync, threads, typing, edits, receipts, and media. Enable
`matrix-native-encryption` for E2EE. This is a separate contract from the
plaintext restore API: it accepts the host's existing SDK store path and does
not create a new storage format or migrate the host's data. The host supplies
and protects credentials, chooses the permitted rooms and senders, and owns
its application state. It can require encryption before startup; the adapter
refuses that requirement when unavailable. The dedicated plaintext restore
API is not exposed in an explicitly encryption-enabled build.
