# Chat Connector SDK and developer tools

Routine PRs run the preflight. Dispatch the native release workflow on the
tested main revision to qualify Linux and macOS and collect the four-platform
assets. This workflow covers the developer tools. The Rust SDK uses the
separate crates.io publication procedure.

The SDK is a Rust library. Its default features are empty. Enable the provider
features your application uses. The host application supplies authentication,
network hosting, and permissions. The native packages contain two developer
fixtures that exercise the public WebChat API with synthetic data.

Rust applications can [install the crate directly](#use-the-registry-sdk).
The filenames below describe 0.4.0. Check [published releases](https://github.com/soulsteads/soulsteads-chat-connector/releases) for availability.
Use the checksum manifest from that same release.

| Host | Archive | Optional Debian package |
| --- | --- | --- |
| Linux x86-64 | `soulsteads-chat-connector-v0.4.0-linux-x86_64.tar.gz` | `soulsteads-chat-connector_0.4.0-1_amd64.deb` |
| Linux ARM64 | `soulsteads-chat-connector-v0.4.0-linux-aarch64.tar.gz` | `soulsteads-chat-connector_0.4.0-1_arm64.deb` |
| macOS Intel | `soulsteads-chat-connector-v0.4.0-macos-x86_64.tar.gz` | |
| macOS Apple silicon | `soulsteads-chat-connector-v0.4.0-macos-arm64.tar.gz` | |

Linux archives are GNU/Linux builds qualified on Ubuntu 24.04 with glibc
2.39. Use `dpkg-deb -f ./FILE.deb Depends` to inspect the exact architecture's
actual Debian runtime requirements. macOS archives are qualified on native
macOS 15 and do not carry Developer ID signing or notarization.

## Try the local developer tooling

Open the repository's [published releases](https://github.com/soulsteads/soulsteads-chat-connector/releases).
Download the file for your platform and `SHA256SUMS` from the same release.
Use the exact filename in this example.

```sh
asset=soulsteads-chat-connector-v0.4.0-linux-x86_64.tar.gz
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

Check [available versions](https://crates.io/crates/soulsteads-chat-connector/versions) before upgrading.
To try 0.4.0 before publication, use `path = "../soulsteads-chat-connector"`
in place of `version` with this checkout next to your app.

Add the SDK
to your application's `Cargo.toml`. This example enables Telegram.

```toml
[dependencies]
soulsteads-chat-connector = { version = "0.4.0", default-features = false, features = ["telegram"] }
```

Choose the provider features you need in the [Rust quickstart](RUST-QUICKSTART.md).
The registry package contains Rust sources, tests, provider examples, Cargo
metadata, the guide and license notices. The [first release record](REGISTRY-PUBLISH.md)
explains why the two historical 0.3.0 archives have distinct checksums.

## Use the standalone source SDK

Download `soulsteads-chat-connector-0.4.0.crate` from [GitHub releases](https://github.com/soulsteads/soulsteads-chat-connector/releases)
and verify its row in the GitHub `SHA256SUMS`. Extract it next to your
application and point Cargo to that source directory.

```sh
tar -xzf soulsteads-chat-connector-0.4.0.crate
```

```toml
[dependencies]
soulsteads-chat-connector = { path = "../soulsteads-chat-connector-0.4.0", default-features = false }
```

Use the shared API described in [Connect an app](CONNECT-AN-APP.md).
Add an existing feature such as `web` or `telegram` when you need that
adapter. The archive provides project source and a lockfile. A new Rust
environment needs its ordinary crates.io dependencies before it can build
offline. From the matching Git checkout, with the dependency cache populated and
the original crate file available, run
`bash scripts/check-default-sdk.sh ../soulsteads-chat-connector-0.4.0.crate`.
The check compiles a separate Rust caller against the public command catalog
and makes no provider calls.

## Release operator handoff

After merging, dispatch [Native SDK release](../.github/workflows/release.yml)
on `main` with the full reviewed commit ID as `expected_sha`. Select the
successful exact-main manual run and download its verified aggregate. Check
the run attempt and source SHA, then run `shasum -a 256 -c SHA256SUMS` against
the four native archives, two Debian packages and source crate. Do not mix
attempts.

Stage these same verified bytes through a separately authorized GitHub draft
for a tag at that commit. Download the manifest and compare every staged
asset digest before publishing. The published event only validates the
existing release and never starts another build. No registry publication is
part of this workflow.

Follow [Publish the Rust SDK](PUBLISHING.md) for crates.io releases.
Run the script's verification mode against the public registry before
switching downstream consumers to a new version.
