# Select a chat from its link

Enable the `chat-selection` Cargo feature and use `ChatReference::parse` for
an operator-entered link. Pass the selected `Provider` and its saved Matrix
homeserver or Mattermost base URL when applicable. `exact_id` can show an ID
already present in a link. `resolve` can confirm a channel or look up an alias
with the connector's saved credential.

| Provider | Examples | Result |
| --- | --- | --- |
| Telegram | `https://t.me/c/23456789/123`, `https://t.me/example_chat/123` | The private message link maps to Bot API room ID `-1000023456789`. A public username uses `getChat`. Private invites cannot be resolved by the Bot API without joining. |
| Slack | `https://app.slack.com/client/T1234/C1234`, `https://team.slack.com/archives/C1234/p123456` | The bot's workspace and exact channel are checked. Workspace and Slack Connect invitations do not select one channel. |
| Discord | `https://discord.com/channels/1234/5678`, `https://discord.gg/example` | The bot checks the exact guild and message channel or thread. An invite resolves only when Discord returns one supported channel in the verified guild. |
| Matrix | `https://matrix.to/#/!room:example.org`, `https://matrix.to/#/#alias:example.org`, `matrix:roomid/room:example.org` | Room IDs can be read directly. An alias uses the configured homeserver's room directory. Server hints in copied links do not add lookup destinations. |
| Mattermost | `https://chat.example.org/team/channels/project`, `https://chat.example.org/team/pl/abcdefghijklmnopqrstuvwxy1` | Read the channel or resolve the post's channel within the configured server and team. Team invitations do not select a channel. |
| WhatsApp | `https://wa.me/15550101234`, `https://chat.whatsapp.com/example` | Use the exact phone or linked-device chat address. With `whatsapp-linked-device` on Unix, `resolve_linked_whatsapp` can read a single group ID through an already connected device. Community invitations do not select a chat. |

Link selection does not join chats, reserve a consumer, send messages, or grant
access. Lookups use fixed provider endpoints or the explicitly configured
server. They refuse redirects, limit time and response size, and return an ID
or a redacted error. Show the resolved ID for review before applying it to the
host's access policy. Keep invitation links out of logs and saved settings.
