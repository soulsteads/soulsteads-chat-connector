#!/bin/sh
# shellcheck disable=SC2016 # Run quoted commands inside the image.
# Run the installed CLI against disposable private state with no external network.
set -eu
engine=${1:-docker}
image=${2:-localhost/soulsteads-chat-connector:smoke}
suffix=$(od -An -N 8 -tx1 /dev/urandom | tr -d " \n")
volume=$("$engine" volume create "soulsteads-smoke-$suffix")
trap '"$engine" volume rm "$volume" >/dev/null' EXIT
run() {
    "$engine" run --rm --network none --read-only --tmpfs /tmp --cap-drop ALL \
        --security-opt no-new-privileges --mount "type=volume,source=$volume,target=/data" "$@"
}
run --entrypoint sh "$image" -ec '
    test "$(id -u)" = 10001 && test -w /data && test -r /usr/share/doc/soulsteads-chat-connector/NOTICE
'
run "$image" --version
run --entrypoint soulsteads-chat-approval-fixture "$image" --version
run -e SOULSTEADS_WEB_UI=false -e WEB_CHAT_PORT=invalid "$image" --no-web-ui 2>&1 | grep -F 'Web UI disabled.'
run --entrypoint sh "$image" -ec '
    WEB_CHAT_PORT=17980 soulsteads-chat-web-fixture &
    listener=$!
    trap "kill $listener 2>/dev/null || true" EXIT
    for _ in 1 2 3 4 5; do
        if bash -c "exec 3<>/dev/tcp/127.0.0.1/17980" 2>/dev/null; then exit 0; fi
        sleep 1
    done
    exit 1
'
