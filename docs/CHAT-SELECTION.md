# Select a chat from its link

Enable the `chat-selection` Cargo feature and use `ChatReference::parse` for
an operator-entered link. Pass the selected `Provider` and its saved Matrix
homeserver or Mattermost base URL when applicable. `exact_id` can show an ID
already present in a link. `resolve` can confirm a channel or look up an alias
with the connector's saved credential.

| Provider | Examples | Result |
| --- | --- | --- |
| Telegram | `https://t.me/c/23456789/123`, `https://t.me/example_chat/123` | The private message link maps to Bot API room ID `-1000023456789`. `getChat` verifies a public username against the chat's primary or active names. Private invites require an operator to open the chat and copy its room or message link. |
| Slack | `https://app.slack.com/client/T1234/C1234`, `https://team.slack.com/archives/C1234/p123456` | The bot's workspace and exact channel are checked. Workspace and Slack Connect invitations do not select one channel. |
| Discord | `https://discord.com/channels/1234/5678`, `https://discord.gg/example` | The bot checks the exact guild and message channel or thread. An invite resolves only when Discord returns one supported channel in the verified guild. |
| Matrix | `https://matrix.to/#/!room:example.org`, `https://matrix.to/#/#alias:example.org`, `matrix:roomid/room:example.org` | Room IDs can be read directly. An alias uses the configured homeserver's room directory. Server hints in copied links do not add lookup destinations. |
| Mattermost | `https://chat.example.org/team/channels/project`, `https://chat.example.org/team/pl/abcdefghijklmnopqrstuvwxy1` | Read a team channel on the configured server. A direct or group-direct post permalink resolves by its verified channel ID. Thread controls require a verified team. Team invitations do not select a channel. |
| WhatsApp | `https://wa.me/15550101234`, `https://chat.whatsapp.com/example` | Use the exact phone or linked-device chat address. With `whatsapp-linked-device` on Unix, `resolve_linked_whatsapp` can read one ordinary group ID through an already connected device. Community parents, hidden groups and suspended groups are excluded. |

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

| Provider | Inventory | Limits and alternatives |
| --- | --- | --- |
| Slack | Reads the saved identity's member conversations one type at a time in its workspace. A missing scope stays visible as an incomplete result across subsequent pages. | Public channels, private channels, group DMs and one-to-one DMs depend on the token's read scopes. DMs may show only their ID. In another workspace use its configured connection and copy an exact channel link. |
| Discord | Reads joined guilds and text or announcement channels visible under the bot's role and member overrides. Labels include the guild when available. | One guild can contribute several pages. An unavailable guild can be skipped when a later guild is known. DMs and threads are outside the inventory. A supported thread link selects its own channel ID. |
| Matrix | Reads joined rooms from the configured homeserver and uses room names when available. | Room aliases resolve through that homeserver. A server hint in a copied link cannot add a lookup destination. Unnamed rooms show their ID. |
| Mattermost | Reads the current user's member channels across teams through the Mattermost 6.1 or later API. Labels include the team when its name is available. | Direct and group-direct conversations show their IDs. A team metadata failure leaves ordinary channels usable with their channel names. Use a copied channel or post link when the inventory is unavailable. |
| WhatsApp | `GroupSelector::discover_chats` requests participating groups on an active Unix linked-device connection. Hidden, suspended and community parent entries are excluded. | The request excludes descriptions and member lists. Use an exact address for an individual chat. Business Cloud and linked-device connections use separate APIs. An invitation lookup returns the ID without joining or changing membership. |
| Telegram | The Bot API has no read-only room inventory. `BotInboundMessage::chat_title` supplies bounded group titles from events already admitted by the host. | Use a copied chat link or room ID for a conversation the bot has yet to see. A host can offer recent admitted rooms from its existing poller. Private display names are excluded. |

Each Connector page returns up to 24 entries. Matrix, Mattermost and linked
WhatsApp reread their inventory when fetching the next page, so membership or
room changes can affect the result while browsing. Times and response sizes
are bounded. Configured server discovery uses HTTPS or a numeric HTTP loopback
address.

Displaying the list does not open a session, start polling, join a room, or
change who can talk to the agent. Apply selected IDs through normal host policy.
