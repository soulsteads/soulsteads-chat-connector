# Run Chat Connector in a container

From the repository root, build the Linux image with Docker or Podman and
check it using disposable, network-isolated state.

```sh
engine=docker  # or podman
image=localhost/soulsteads-chat-connector:local
"$engine" build -t "$image" .
sh scripts/smoke-container.sh "$engine" "$image"
```

The default command displays help. The image runs as UID/GID 10001 and
uses a private home under `/data`. Use a dedicated local volume. Avoid host
home directories, credentials in build contexts and engine sockets.

## Try the developer fixtures

Run one fixture at a time on a trusted Linux host with host networking.
These are synthetic, unauthenticated demos. They bind directly to
loopback, use no bot tokens and never establish a real provider connection.

```sh
"$engine" run --rm --network host --read-only --tmpfs /tmp \
  -e WEB_CHAT_PORT=17980 --entrypoint soulsteads-chat-web-fixture "$image"
"$engine" run --rm --network host --read-only --tmpfs /tmp \
  -e WEB_CHAT_PORT=17981 --entrypoint soulsteads-chat-approval-fixture "$image"
```

Open the local address printed by each fixture. Send a harmless message and
check the synthetic reply or approval controls. Stop with Ctrl-C. Pass
`--no-web-ui` after the image or set `-e SOULSTEADS_WEB_UI=false` to exit
without starting that fixture's listener.

Real providers are library features linked into a host such as Agent
Messaging. The [Web guide](WEB.md) explains the developer fixtures.
Keep approval and provider credentials outside test data.
