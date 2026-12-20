#!/usr/bin/env bash
# Test the source crate as a standalone default-feature-free dependency.
set -euo pipefail
[[ $# == 1 && -f "$1" ]] || { echo "Usage: bash scripts/check-default-sdk.sh SOURCE.crate" >&2; exit 2; }
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
mkdir "$root/sdk" "$root/caller" "$root/caller/src"
tar -xzf "$1" -C "$root/sdk" --strip-components=1
(cd "$root/sdk" && shasum -a 256 -c THIRD-PARTY-NOTICES.sha256)
cat > "$root/caller/Cargo.toml" <<'TOML'
[package]
name = "local-connector-sdk-probe"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
soulsteads-chat-connector = { path = "../sdk", default-features = false }
TOML
cat > "$root/caller/src/main.rs" <<'RS'
use soulsteads_chat_connector::commands::{CommandCatalog, CommandSpec, ParsedCommand};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let commands = [CommandSpec {
        name: "review",
        description: "Review a draft",
    }];
    let catalog = CommandCatalog::new(&commands)?;
    assert!(matches!(
        catalog.parse("/review draft-1", None),
        ParsedCommand::Matched(call) if call.command.name == "review" && call.arguments == "draft-1"
    ));
    assert!(matches!(catalog.parse("/unknown draft-1", None), ParsedCommand::Unknown));
    println!("Default-feature-free source SDK parsed a synthetic command.");
    Ok(())
}
RS
# Seed exact dependency versions, then let Cargo update only the consumer root.
cp "$root/sdk/Cargo.lock" "$root/caller/Cargo.lock"
cargo run --offline --manifest-path "$root/caller/Cargo.toml"
cargo run --locked --offline --manifest-path "$root/caller/Cargo.toml"
