# First crates.io release record

[Chat Connector 0.3.0](https://crates.io/crates/soulsteads-chat-connector/0.3.0)
was published on December 29, 2026. Use the [publishing guide](PUBLISHING.md)
to verify it or prepare another release. The original first-publication workflow
has been retired.

## Which archive do I have?

Both archives are named `soulsteads-chat-connector-0.3.0.crate`. Keep them
in separate directories. The [source and checksum table](PUBLISHING.md#reproduce-the-first-release)
identifies each one.

- **crates.io** distributes the 152-file Rust SDK. The [public archive](https://static.crates.io/crates/soulsteads-chat-connector/soulsteads-chat-connector-0.3.0.crate)
  contains the shared crates.io and rustdoc guide. Cargo records the registry
  checksum in a consuming application's lockfile.
- **GitHub** distributes the original 235-file source package alongside four
  native archives and two Debian packages. Its [checksum manifest](https://github.com/soulsteads/soulsteads-chat-connector/releases/download/v0.3.0/SHA256SUMS)
  applies to those GitHub files only.

The packages have the same Rust implementation, feature definitions and
dependency versions. The crates.io source adds the documentation include in
`src/lib.rs`, selects the Rust payload in the manifest and updates the recorded
manifest checksum in the notices. Cargo embeds each source commit in
`.cargo_vcs_info.json`.

## What was verified?

1. The [native release run](https://github.com/soulsteads/soulsteads-chat-connector/actions/runs/52494174365)
   built the original tagged SDK. The [published release check](https://github.com/soulsteads/soulsteads-chat-connector/actions/runs/52544859172)
   verified the eight GitHub assets.
2. The [historical qualification](https://github.com/soulsteads/soulsteads-chat-connector/actions/runs/52577178779)
   reproduced the GitHub source package from a fresh Cargo cache with upload
   disabled. The [original workflow](https://github.com/soulsteads/soulsteads-chat-connector/blob/666928dc4b4d/.github/workflows/publish-crate.yml)
   records the checks that applied before the crate name was registered.
3. The smaller package passed its own dry run and independent consumer checks.
   After publication, the public index, downloaded archive, embedded Git commit
   and fresh consumer lock all matched the reviewed package. The example in
   the guide printed `status: build`.

Repeat the public checks from a checkout with Python 3.11 or newer and Cargo.

```sh
python3 -B scripts/publish-crate.py --verify 0.3.0
```

To reproduce the GitHub package separately, fetch the annotated tag and run
the historical check with Rust 1.100.0.

```sh
RUSTUP_TOOLCHAIN=1.100.0 bash scripts/qualify-release-source.sh
```

Neither check requires a publishing token.
