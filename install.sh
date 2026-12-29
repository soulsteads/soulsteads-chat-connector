#!/usr/bin/env bash
# Delegate package selection and verification to the reviewed suite installer.
{
set -euo pipefail
umask 077
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
revision=e5b4ecc841c3649a41ff0637652a3fc14f4d909f
expected=c8fb3c799c4031920e9d5ad9ede12ff58326a54598d34a8ed5a1517612369fab
curl -fsSL "https://raw.githubusercontent.com/soulsteads/soulsteads/$revision/install.sh" -o "$tmp/installer"
if command -v sha256sum >/dev/null; then
    actual=$(sha256sum <"$tmp/installer")
else
    actual=$(shasum -a 256 <"$tmp/installer")
fi
[[ ${actual%% *} == "$expected" ]] || { echo 'Installer verification failed.' >&2; exit 1; }
bash "$tmp/installer" chat-connector
}
