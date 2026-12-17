# Mattermost

Create a dedicated [Mattermost bot account](https://docs.mattermost.com/developers/integrate/reference/bot-accounts)
and add it to a test channel where it can read and post. Provide the site's HTTPS
URL (including any installation subpath, not `/api/v4`), bot token and user ID,
and the test channel's and test user's IDs:

```sh
cargo run --locked --features mattermost --example mattermost
```

Set `MATTERMOST_SITE_URL`, `MATTERMOST_BOT_TOKEN`,
`MATTERMOST_BOT_USER_ID`, `MATTERMOST_ALLOWED_CHANNEL_ID`, and
`MATTERMOST_ALLOWED_USER_ID` privately. The bot replies `pong` in the original
thread only when the allowed user sends `ping` in that channel. It verifies
the bot token and authenticates a WebSocket directly, so there is no public
webhook to host. It filters bot, webhook, system, and empty posts. Reconnect
and backfill are not automatic.

Mattermost may still render Markdown and link previews according to server
settings. Replies break actionable @ mentions and request silent delivery on
servers that support it.


## Native slash commands

Register a custom slash command in [Mattermost's integration settings](https://docs.mattermost.com/developers/integrate/slash-commands/custom),
enable autocomplete, and set the request method to POST. Point it at a host-owned
HTTPS route. Keep the command token private; it is not the bot's API token.

Use `MattermostSlashCommand::new` to bind the configured team, token, and
catalog entry. At the route, cap reads at 16 KiB before calling `admit` with
the Authorization and Content-Type headers and raw form body. Pass your usual
`AccessPolicy` with explicit `Interaction::Command` rules. The adapter rejects
callbacks without an explicit thread root field instead of treating them as
main chat. Some older integrations may omit the field.

Only dispatch the admitted invocation. Mattermost renders the JSON reply in its
own client; use an ephemeral response for a private settings change or feedback.
The adapter does not open a listener, publish menus, follow response URLs, or
automatically run a command. Hosts own dispatch, retries, and deduplication.

For disposable official-client QA, `mattermost_slash_fixture` is a stdin/stdout
callback helper. It checks one catalog entry against operator-provided fixture
IDs and returns a fixed test response; it is not a production server.
