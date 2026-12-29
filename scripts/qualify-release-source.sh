#!/usr/bin/env bash
# Reproduce the original GitHub SDK. The registry distribution has its own
# source commit and is checked with publish-crate.py --verify 0.3.0.
set -euo pipefail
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
    python3 -B "$policy" check-package "$crate"
    test -z "$(git status --porcelain)"
    shasum -a 256 "$crate"
)
