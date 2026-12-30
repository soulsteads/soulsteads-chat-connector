#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

git diff --check
git diff --cached --check
bash -n validate.sh
bash -n build.sh
bash -n install.sh
(cd vendor && shasum -a 256 -c soulsteads-build.sha256)
cargo metadata --locked --no-deps --format-version 1 >/dev/null

if [[ $# == 1 && $1 == --quick ]]; then exit 0; fi
if [[ $# != 0 ]]; then echo "Usage: $0 [--quick]" >&2; exit 2; fi

python3 -B tests/test_platform_components.py
python3 -B tests/registry_publish_policy.py
python3 -B tests/publish_crate.py
cargo test --locked --all-features --all-targets
cargo check --locked --no-default-features
