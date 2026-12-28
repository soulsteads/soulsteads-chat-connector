#!/usr/bin/env bash
set -e
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
source "$root/vendor/soulsteads-build/build-common.sh"
platform_build_parse "$@"
if [[ "$PLATFORM_BUILD_HELP" == 1 ]]; then
    cat <<'HELP'
Usage: ./build.sh [--install-dir PATH]

Build the Rust SDK with its default, provider-free feature set.
Locked release build; reuse Cargo's build cache. No installation by default.
--install-dir PATH packages and copies the versioned .crate source archive.
An existing different file is not replaced. No CLI or registry publication.
HELP
    exit 0
fi
cd "$root"
platform_build_cargo_library soulsteads-chat-connector
