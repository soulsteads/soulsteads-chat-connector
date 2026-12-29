#!/usr/bin/env bash
# Run only the credential-free, local part of first publication. The manual
# workflow verifies main, the published assets and the native aggregate first.
set -euo pipefail
: "${EXPECTED_CRATE_SHA256:?Set the reviewed source crate checksum}"
unset CARGO_REGISTRY_TOKEN CARGO_REGISTRIES_CRATES_IO_TOKEN CARGO_TARGET_DIR
policy="$PWD/scripts/registry-publish-policy.py"
scratch=$(mktemp -d)
cleanup() {
    if [[ -e "$scratch/sdk/.git" ]]; then
        git worktree remove --force "$scratch/sdk"
    fi
    rm -rf -- "$scratch"
}
trap cleanup EXIT
export CARGO_HOME="$scratch/cargo"
python3 -B "$policy" prepare-source "$scratch/sdk"
(
    cd "$scratch/sdk"
    # Packaging does not fetch dev-dependencies such as axum. Both independent
    # consumers run offline and need the full locked graph in this Cargo home.
    cargo fetch --locked
    cargo package --locked --all-features --registry crates-io
    crate=target/package/soulsteads-chat-connector-0.3.0.crate
    python3 -B "$policy" check-package "$crate"
    bash scripts/check-default-sdk.sh "$crate"
    bash scripts/check-consumer.sh "$crate"
    cargo publish --dry-run --locked --all-features --registry crates-io
    python3 -B "$policy" check-package "$crate"
    test -z "$(git status --porcelain)"
    printf 'Qualified source crate SHA-256: %s\n' "$EXPECTED_CRATE_SHA256"
)
