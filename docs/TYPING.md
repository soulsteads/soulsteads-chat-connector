# Typing indicators

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Show that work is in progress without posting a placeholder chat message.

## Start and stop an indicator

1. Admit the original message in your host.
2. Import `soulsteads_chat_connector::Chat`, then call
   `connector.indicate_typing(&message).await`.
3. Continue processing and deliver the reply. If the host renews the signal,
   stop renewing when the turn ends and honor rate limits.

The shared API sends one ephemeral signal at the original destination. It
doesn't start a timer, retry, or broaden the destination.

| Result | What it means |
| --- | --- |
| `Sent` | Server accepted the signal; not proof a client displayed it. |
| `Unsupported` | No signal or substitute was sent; continue with the reply. |
| Error | Independent of reply delivery; do not retry blindly. |

## Provider behavior

| Connector | Behavior |
|---|---|
| [Telegram](https://core.telegram.org/bots/api#sendchataction) | The original chat or forum topic. |
| [Discord](https://docs.discord.com/developers/resources/channel#trigger-typing-indicator) | The original channel or thread. |
| [Mattermost](https://github.com/mattermost/mattermost/blob/master/api/v4/source/users.yaml) | The original channel or thread, on server version 5.26 or later. |
| [Matrix](https://spec.matrix.org/latest/client-server-api/#put_matrixclientv3roomsroomidtypinguserid) | The original unencrypted room for non-threaded messages. The Matrix endpoint is room-wide, so a threaded message returns `Unsupported`. |
| [Slack](https://docs.slack.dev/legacy/legacy-rtm-api/) | `Unsupported` on this Events API/Web API connector. It does not use legacy RTM. |
| [WhatsApp Business](https://developers.facebook.com/documentation/business-messaging/whatsapp/typing-indicators) | `Unsupported` for generic typing: Meta's API also marks the message read. If you intend to send a read receipt, explicitly call `WhatsApp::typing_and_mark_read`. |
| [Web chat](WEB.md) | Temporary status in the original browser conversation. |
