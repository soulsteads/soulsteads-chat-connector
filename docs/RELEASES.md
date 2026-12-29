# Chat Connector SDK and developer tools

Routine PRs run the preflight. Dispatch the native release workflow on the
tested main revision to qualify Linux and macOS and collect the four-platform
assets. This workflow covers the developer tools. The Rust SDK uses the
separate crates.io publication procedure.

The SDK is a Rust library. Its default features are empty. Enable the provider
features your application uses. The host application supplies authentication,
network hosting, and permissions. The native packages contain two developer
fixtures that exercise the public WebChat API with synthetic data.

The filenames below are for v0.3.0. Use them only when the matching
[published GitHub release](https://github.com/soulsteads/soulsteads-chat-connector/releases)
and its verified checksum manifest are available. Until then, use the assets
and manifest from the existing published version.

| Host | Archive | Optional Debian package |
| --- | --- | --- |
| Linux x86-64 | `soulsteads-chat-connector-v0.3.0-linux-x86_64.tar.gz` | `soulsteads-chat-connector_0.3.0-1_amd64.deb` |
| Linux ARM64 | `soulsteads-chat-connector-v0.3.0-linux-aarch64.tar.gz` | `soulsteads-chat-connector_0.3.0-1_arm64.deb` |
| macOS Intel | `soulsteads-chat-connector-v0.3.0-macos-x86_64.tar.gz` | |
| macOS Apple silicon | `soulsteads-chat-connector-v0.3.0-macos-arm64.tar.gz` | |

Linux archives are GNU/Linux builds qualified on Ubuntu 24.04 with glibc
2.39. Use `dpkg-deb -f ./FILE.deb Depends` to inspect the exact architecture's
actual Debian runtime requirements. macOS archives are qualified on native
macOS 15 and do not carry Developer ID signing or notarization.

## Try the local developer tooling

Open the repository's [published releases](https://github.com/soulsteads/soulsteads-chat-connector/releases).
Download the file for your platform and `SHA256SUMS` from the same release.
Use the exact filename in this example.

```sh
asset=soulsteads-chat-connector-v0.3.0-linux-x86_64.tar.gz
entry=$(awk -v asset="$asset" '$2==asset {print; n++} END {exit n!=1}' SHA256SUMS) &&
  printf '%s\n' "$entry" | shasum -a 256 -c - &&
  tar -xzf "$asset"
```

Run either command from the extracted directory. Help and version requests
exit without starting a listener. Starting a fixture binds only IPv4
loopback and prints the local URL. Stop it with Ctrl+C.

```sh
cd soulsteads-chat-connector-linux-x86_64
./soulsteads-chat-web-fixture --help
WEB_CHAT_PORT=0 ./soulsteads-chat-web-fixture
./soulsteads-chat-approval-fixture --thread
```

With a verified Linux Debian package, `sudo apt install ./FILE.deb` installs
both commands on PATH and the notices in
`/usr/share/doc/soulsteads-chat-connector/`. Installation never creates a
service, opens a listener, or contacts a chat provider. Fixtures keep data
in memory and issue no provider messages. Do not put the fixtures behind a
proxy or enter private input.

## Use the registry SDK

The registry distribution starts with version 0.3.0 once
[crates.io lists that version](https://crates.io/crates/soulsteads-chat-connector/0.3.0).
Check the listing before using this dependency.

```toml
[dependencies]
soulsteads-chat-connector = { version = "0.3.0", default-features = false, features = ["telegram"] }
```

Choose only the provider features you need. If that version has not reached the
registry yet, use the verified standalone source SDK or a reviewed Git revision
as described below and in the [Rust quickstart](RUST-QUICKSTART.md).

## Use the standalone source SDK

Download `soulsteads-chat-connector-0.3.0.crate` and verify its row in
`SHA256SUMS`. Extract it next to your application and point Cargo to that
source directory.

```sh
tar -xzf soulsteads-chat-connector-0.3.0.crate
```

```toml
[dependencies]
soulsteads-chat-connector = { path = "../soulsteads-chat-connector-0.3.0", default-features = false }
```

Use the shared API described in [Connect an app](CONNECT-AN-APP.md).
Add an existing feature such as `web` or `telegram` when you need that
adapter. The archive provides project source and a lockfile. A new Rust
environment needs its ordinary crates.io dependencies before it can build
offline. From the unpacked source, with that cache populated and the original
crate file available, run
`bash scripts/check-default-sdk.sh ../soulsteads-chat-connector-0.3.0.crate`.
The check compiles a separate Rust caller against the public command catalog
and makes no provider calls.

## Release operator handoff

A PR qualifies the same four targets as one exact-main manual dispatch. PR
outputs are review evidence. After merging, supply the full current main
SHA as `expected_sha` in the Native SDK release workflow. Select the
successful exact-main manual run and download its verified aggregate. Check
the run attempt and source SHA, then run `shasum -a 256 -c SHA256SUMS` against
the four native archives, two Debian packages and source crate. Do not mix
attempts.

Stage these same verified bytes through a separately authorized GitHub draft
for a tag at that commit. Download the manifest and compare every staged
asset digest before publishing. The published event only validates the
existing release and never starts another build. No registry publication is
part of this workflow. For a first registry publication, use an authorized
crates.io account and the exact qualified release source. First run
`cargo publish --dry-run --locked --all-features`. Inspect the package,
verify its version and notices, and independently check the archived SDK in a
fresh consumer. Publish only after the source and release gates pass. Use a
scoped API token for the first publish. Configure
[Trusted Publishing](https://crates.io/docs/trusted-publishing)
for later releases. Verify the new version in the public registry before
switching downstream consumers to it.

See [First crates.io publication](REGISTRY-PUBLISH.md) for qualification
without an upload, the protected publication option and the local handoff.
