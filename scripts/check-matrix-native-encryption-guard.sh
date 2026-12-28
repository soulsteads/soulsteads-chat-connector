#!/usr/bin/env bash
# Compile-only negative consumer; never creates a session or contacts Matrix.
set -euo pipefail
cd "$(dirname "$0")/.."
fixture=tests/fixtures/matrix-native-encryption-guard/Cargo.toml
log=$(mktemp)
trap 'rm -f "$log"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo fetch --locked --manifest-path "$fixture"
for surface in legacy gateway; do
    # Hosted CI sets CARGO_TERM_COLOR=always; match uncolored diagnostics.
    if cargo check --color never --message-format=human --locked --offline \
        --manifest-path "$fixture" --no-default-features --features "$surface" >"$log" 2>&1; then
        echo "Matrix $surface plaintext guard failed: unified SDK E2EE compiled." >&2
        exit 1
    fi
    # Only the specific type guard may fail. A dependency error, or a
    # consumer import that fails after Connector builds, is not a pass.
    if [[ $(grep -Ec '^error(\[E[0-9]+\])?:' "$log") -ne 2 ]] ||
       ! grep -Fxq 'error[E0308]: mismatched types' "$log" ||
       ! grep -Fq 'src/matrix_native.rs:' "$log" ||
       ! grep -Fq 'const _: fn(&Client) = Client::encryption;' "$log" ||
       ! grep -Fq 'matrix_sdk::encryption::Encryption' "$log" ||
       ! grep -Fxq 'error: could not compile `soulsteads-chat-connector` (lib) due to 1 previous error' "$log"; then
        cat "$log" >&2
        exit 1
    fi
    echo "Unified Matrix SDK E2EE refused at the $surface plaintext compile guard."
done
