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

## List chats using the saved connection

`chat_selection::discovery::discover_chats` returns a bounded page of exact IDs
and optional plain-text room names. Use the connector's existing credential and
approved server. Retain an opaque `ChatCursor` with that connection and the
authenticated operator for its next page. `partial` means some chat types or
scopes did not contribute to the inventory. Continue offering direct links and
IDs whenever an operator cannot find the intended conversation.

| Provider | Inventory |
| --- | --- |
| Slack | Read the bot's existing member conversations, with one type per lookup. A missing private-channel or DM scope does not hide accessible public channels. Direct chats can appear with only their ID. |
| Discord | Read joined guilds and the text or announcement channels visible to the bot under the current member roles and channel overrides. Use direct links for accessible threads. DMs do not appear in this list. |
| Matrix | Read currently joined rooms from the approved homeserver. Use a room name when available and the ID otherwise. |
| Mattermost | Read the current user's member channels through the Mattermost 6.1 or later API. Private conversations can appear with only their ID. |
| WhatsApp | Use `GroupSelector::discover_chats` on an already connected device. It requests participating groups without descriptions or member lists and omits hidden, suspended and community parent entries. |
| Telegram | The Bot API has no read-only room inventory. Use a copied chat link or a room ID. Hosts can use `BotInboundMessage::chat_title` for group titles from messages they have already admitted. |

Displaying the list does not open a session, start polling, join a room, or
change who can talk to the agent. Apply selected IDs through normal host policy.
