# Mattermost

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Connect a test bot directly to Mattermost's authenticated WebSocket. You
do not need to host a public webhook for ordinary messages.

## Get your first reply

1. Create a dedicated [Mattermost bot account](https://docs.mattermost.com/developers/integrate/reference/bot-accounts)
   and add it to a test channel where it can read and post.
2. Configure the example privately:

   | Setting | Value |
   | --- | --- |
   | `MATTERMOST_SITE_URL` | HTTPS site URL, including installation subpath if any; omit `/api/v4` |
   | `MATTERMOST_BOT_TOKEN` | The bot's token |
   | `MATTERMOST_BOT_USER_ID` | The bot's user ID |
   | `MATTERMOST_ALLOWED_CHANNEL_ID` | Test channel ID |
   | `MATTERMOST_ALLOWED_USER_ID` | Test human's user ID |

3. Run from the checkout:

   ```sh
   cargo run --locked --features mattermost --example mattermost
   ```

4. Send `ping` from the allowed user in that channel. Expect `pong` in its
   original reply thread. Other users and channels must not trigger a reply.

The connector verifies the bot token, authenticates the WebSocket, and filters
bot, webhook, system and empty posts. Reconnect and backfill are not automatic.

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

### Buttons and static list pickers

Use the admitted Mattermost `Message`, a team ID, and an operator-configured
HTTPS callback endpoint. `MattermostChoiceRoute::new(team_id, callback_url)`
validates the route. Pass a `MattermostChoiceMenu::Buttons(&choices)` (up to five)
or `MattermostChoiceMenu::StaticList { label, choices: &choices }` (up to 25)
to `Mattermost::post_choices`. Each choice has a unique alphanumeric ID and a
short label. The prompt stays in the main channel or the exact source thread,
and a choice is only admitted for the original actor with command access in that
context. This uses interactive attachments, not dynamic channels or user lists,
and is separate from slash-command registration.

#### Admit a choice callback

1. Generate 32 independent random bytes for each prompt with the host's
   cryptographic RNG. Keep the returned `MattermostPendingChoice` privately,
   keyed by its post ID, with a short expiry.
2. Route callbacks only through a trusted Mattermost network or authenticated
   reverse proxy. Mattermost sends HTTPS POST with a JSON body; cap reads at
   16 KiB.
3. Use the callback post ID only to find candidate state, then call
   `pending.admit(content_type, body, &policy)`. The library verifies the
   private integration nonce and exact team, actor, channel and issued post ID.
4. Use the returned registered choice and stored thread, never a thread claim
   from the callback. The nonce is not a general public webhook signature.

The host atomically claims the pending selection once, checks any additional
business permission, and owns what happens next. Expired, duplicate, or
unrecognized actions must not change state. These controls do not grant approval
or run tools. For a no-op Mattermost acknowledgment, return HTTP 200 with an
empty JSON object; decide separately how to display the result to the user.
