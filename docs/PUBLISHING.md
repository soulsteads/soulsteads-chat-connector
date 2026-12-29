# Publish the Rust SDK

Use [scripts/publish-crate.py](../scripts/publish-crate.py) from a full Git checkout.
The default command prepares and tests a source package. Only `--publish` can upload
it. Native tools and Debian packages have a [separate release process](RELEASES.md).

To check the [published 0.3.0 crate](https://crates.io/crates/soulsteads-chat-connector/0.3.0)
from a checkout, run `python3 -B scripts/publish-crate.py --verify 0.3.0`.
No token is needed. See the [release record](REGISTRY-PUBLISH.md) for the two
different 0.3.0 source archives.

## Prepare a version

1. Set the release version in `Cargo.toml` and refresh `Cargo.lock`. Update the
   version in [the crate guide](../CRATE-README.md), its links and the changelog.
   Review dependency and license changes. Update the version and the SHA-256
   lines for both files in `THIRD-PARTY-NOTICES`, then run
   `shasum -a 256 THIRD-PARTY-NOTICES > THIRD-PARTY-NOTICES.sha256`.
   Commit the reviewed changes and push that revision.
2. Check CI for that revision. Use Python 3.11 or later, Bash, Git, Cargo, and
   the same Rust toolchain for both runs. The first release used Rust 1.100.0.
   Run the commands on a trusted machine with enough room for a fresh Cargo
   cache. Choose a temporary directory outside any tree with local Cargo
   configuration. The script refuses settings that could change the registry
   or select a different credential provider.
3. From the clean checkout, run the following commands.

```bash
cargo package --list --locked
python3 -B scripts/publish-crate.py
```

The script creates a temporary checkout and Cargo home. It fetches the locked
dependencies, inspects the archive and runs the first example from the guide
against the unpacked library with provider features off. The output should be
`status: build`. It also checks the provider integrations, runs the documentation
examples and performs a Cargo dry run. Review the version, source revision
and SHA-256 printed at the end. A dry run on a newer commit gives a new
checksum even when the Rust source has stayed the same.

The allowed payload consists of Cargo metadata, Rust library sources, Rust tests,
provider examples, the crate guide and license notices. Cargo reports that it
omits four development examples. These examples belong to the GitHub checkout.

## Upload once

A release cannot be overwritten. Confirm the version, source and digest before
continuing. A crate owner can create a [short-lived token](https://crates.io/settings/tokens/new)
restricted to `soulsteads-chat-connector` with the `publish-update` scope.

Set the three shell variables below from the reviewed dry run. They are public
release values. The token goes only into the hidden terminal prompt.

```bash
python3 -B scripts/publish-crate.py --revision "$REVISION" \
  --publish "$VERSION" --sha256 "$SHA256"
```

The script checks that the version is available, repeats qualification and
compares the resulting checksum before asking for a token. Cargo packages the
same clean checkout again for upload. It skips compilation because the dry run
already verified the build. Only this one Cargo command receives the token.
The script never saves it or retries an upload. Revoke the token after the
attempt. Keep the reviewed revision and checksum with the release notes.

## Check a release

After a successful upload the script checks the public index, downloads the
archive, compares the checksum and source revision, and runs the README example
in a new project with a fresh Cargo lock. To repeat these checks without a token,
or reconcile an interrupted upload, run the following command.

```bash
python3 -B scripts/publish-crate.py --revision "$REVISION" \
  --verify "$VERSION" --sha256 "$SHA256"
```

Open the [registry page](https://crates.io/crates/soulsteads-chat-connector)
and [API documentation](https://docs.rs/soulsteads-chat-connector) to check the
rendered guide and links. A registry mirror or a docs build can lag behind a
successful upload. If Cargo returns an uncertain result, use `--verify` and
inspect the public record before taking further action.
For future automation, configure [Trusted Publishing](https://crates.io/docs/trusted-publishing)
for a separately reviewed workflow and protected release environment.

## Reproduce the first release

The [GitHub v0.3.0 release](https://github.com/soulsteads/soulsteads-chat-connector/releases/tag/v0.3.0)
includes a full source archive and native tools. The crates.io build has a
smaller file list and a crate-specific README shared with rustdoc. The SDK
implementation, Cargo features, resolved dependencies and licenses match.
Only the crate documentation changed in `src/lib.rs`.

| Distribution | Git source | Files | Archive SHA-256 |
| --- | --- | ---: | --- |
| GitHub | [c2e849d](https://github.com/soulsteads/soulsteads-chat-connector/tree/v0.3.0) | 235 | `d390704115a0…` |
| crates.io | [84d59fc1229a](https://github.com/soulsteads/soulsteads-chat-connector/commit/84d59fc1229a) | 152 | `ed80a308cec6…` |

Find the full checksums in [verification-digests.tsv](../verification-digests.tsv).
The script has the first registry checksum and revision built in. Run
`python3 -B scripts/publish-crate.py --verify 0.3.0` to check this version.
