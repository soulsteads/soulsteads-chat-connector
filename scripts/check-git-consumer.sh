#!/usr/bin/env bash
# Build the README's Telegram example from a new app and Cargo home.
set -euo pipefail

if [[ $# != 1 || ! "$1" =~ ^[0-9a-f]{40}$ ]]; then
    echo "Usage: bash scripts/check-git-consumer.sh <full commit SHA>" >&2
    exit 2
fi
rev=$1
repo=https://github.com/soulsteads/soulsteads-chat-connector
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/src"
cp "$(dirname "$0")/../examples/telegram.rs" "$scratch/src/main.rs"
cd "$scratch"

cat > Cargo.toml <<TOML
[package]
name = "chat-git-consumer-smoke"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
soulsteads-chat-connector = { git = "$repo", rev = "$rev", default-features = false, features = ["telegram"] }
tokio = { version = "1", features = ["macros", "rt"] }
TOML

export CARGO_HOME="$scratch/cargo-home"
export CARGO_TARGET_DIR="$scratch/target"
export CARGO_NET_GIT_FETCH_WITH_CLI=true GIT_TERMINAL_PROMPT=0
if [[ -n "${CHAT_READ_TOKEN:-}" ]]; then
    # GitHub Actions supplies a read-only, same-repo token for this fetch only.
    # Scope the header to this HTTPS repository, not all GitHub requests.
    credential=$(printf 'x-access-token:%s' "$CHAT_READ_TOKEN" | base64 | tr -d '\r\n')
    printf '::add-mask::%s\n' "$credential"
    unset CHAT_READ_TOKEN
    GIT_CONFIG_COUNT=1 \
    GIT_CONFIG_KEY_0="http.$repo.extraheader" \
    GIT_CONFIG_VALUE_0="AUTHORIZATION: basic $credential" \
        cargo fetch
else
    # For a developer, use the existing Git credential helper.
    cargo fetch
fi

if ! grep -Fxq "source = \"git+$repo?rev=$rev#$rev\"" Cargo.lock; then
    echo "Cargo.lock did not retain the requested Git source and revision" >&2
    exit 1
fi
normal=$(cargo tree --offline --locked --edges normal --prefix none)
if grep -Eq '^(soulsteads-acp|agent-client-protocol)( |$)' <<<"$normal"; then
    echo "A Telegram-only consumer unexpectedly pulls in ACP" >&2
    exit 1
fi
cargo build --offline --locked
printf 'Verified Telegram-only Git dependency at %s (no ACP dependency).\n' "$rev"
