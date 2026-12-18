# Typing indicators

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Call `connector.indicate_typing(&message).await` after your app admits an
incoming message. Import `soulsteads_chat_connector::Chat` for this shared API.
This sends one ephemeral signal at its original destination, not a chat
message. It does not start a timer, retry, or use a broader destination as a
fallback. If your app renews a signal, stop on completion and honor rate limits.

- `Sent` means the server accepted the signal, not that a client displayed it.
- `Unsupported` means no signal or substitute was sent. Continue with the reply.
- An error is separate from the reply; don't retry it blindly.

| Connector | Behavior |
|---|---|
| [Telegram](https://core.telegram.org/bots/api#sendchataction) | The original chat or forum topic. |
| [Discord](https://docs.discord.com/developers/resources/channel#trigger-typing-indicator) | The original channel or thread. |
| [Mattermost](https://github.com/mattermost/mattermost/blob/master/api/v4/source/users.yaml) | The original channel or thread, on server version 5.26 or later. |
| [Matrix](https://spec.matrix.org/latest/client-server-api/#put_matrixclientv3roomsroomidtypinguserid) | The original unencrypted room for non-threaded messages. The Matrix endpoint is room-wide, so a threaded message returns `Unsupported`. |
| [Slack](https://docs.slack.dev/legacy/legacy-rtm-api/) | `Unsupported` on this Events API/Web API connector. It does not use legacy RTM. |
| [WhatsApp Business](https://developers.facebook.com/documentation/business-messaging/whatsapp/typing-indicators) | `Unsupported` for generic typing: Meta's API also marks the message read. If you intend to send a read receipt, explicitly call `WhatsApp::typing_and_mark_read`. |
| [Web chat](WEB.md) | Temporary status in the original browser conversation. |
