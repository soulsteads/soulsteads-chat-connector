#!/usr/bin/env bash
# Delegate package selection and verification to the reviewed suite installer.
{
set -euo pipefail
umask 077
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
revision=7ea5098f0f3331dd46353dac6761cb2d62d0eb17
expected=5b04d70a964f24050f131cb16cd069ae6a3d8c45a4c5ff7804889330a066e209
curl -fsSL "https://raw.githubusercontent.com/soulsteads/soulsteads/$revision/install.sh" -o "$tmp/installer"
if command -v sha256sum >/dev/null; then
    actual=$(sha256sum <"$tmp/installer")
else
    actual=$(shasum -a 256 <"$tmp/installer")
fi
[[ ${actual%% *} == "$expected" ]] || { echo 'Installer verification failed.' >&2; exit 1; }
bash "$tmp/installer" chat-connector
}
