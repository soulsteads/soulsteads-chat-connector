# Send and receive files

**[Chat Connector](../README.md)**  /  [All guides](README.md)

The same API works for images and ordinary files. Enable the feature for your
chat app and pass the connector that admitted the message into your handler.
If you only need text, the existing `Chat` and `Reply` APIs are unchanged.

```rust
use soulsteads_chat_connector::{Attachment, AttachmentChat, Error, Message};

async fn reply_with_report(
    chat: &dyn AttachmentChat,
    message: &Message,
    report: Vec<u8>,
) -> Result<(), Error> {
    // The host must already have authenticated and authorized this event.
    if let Some(info) = message.attachment() {
        if let Some(input) = chat.receive_attachment(message).await? {
            // Send input.bytes() to your own analysis pipeline, if appropriate.
            println!("Received {} bytes ({})", input.bytes().len(), info.filename);
        }
    }
    let file = Attachment::new("report.txt", report)?;
    chat.reply_with_attachment(message, "Here's the report.", &file).await?;
    Ok(())
}
```

The crate handles **one file per message, up to 2 MiB**. Files can be sent
without a text caption where the connector accepts file-only events. Do not
treat incoming filenames, MIME types, or file bytes as trusted. A metadata
size of zero can mean the chat app has not reported it yet. Captions are bounded
and presentation depends on the provider.

| Chat app | Inbound | Outbound |
| --- | --- | --- |
| Web chat | Images and files via the host API | Download in the original conversation; no inline execution |
| Discord | First supported Gateway attachment | Native attachment on a reply in the original channel or thread |
| Slack | Hosted file on a signed message event; needs `files:read` | Native file upload in the original thread; needs `files:write` |
| Telegram | Bot API photos and documents | Native document reply, including images as documents to retain the original bytes |
| Mattermost | File attached to an admitted post; metadata may follow the event | Native upload and post in the original channel and thread |
| Matrix | Unencrypted `m.image` and `m.file`; authenticated media requires a v1.11+ homeserver | Native image or file event in an unencrypted room, preserving the thread |
| WhatsApp Business | Image and document events | PNG/JPEG or a supported document (TXT, PDF, Word, Excel, PowerPoint) as a quoted reply |

### Slack migration notes

The host supplies a bounded in-memory `Attachment` after deciding that the
event and file are authorized. The connector obtains a file upload URL, sends
only the bytes to Slack's HTTPS file origin without the bot token, and completes
the upload for the bound conversation. `reply_with_attachment` creates or
preserves the original thread; `reply_with_attachment_in_context` keeps a
main-channel or direct-message event at top level and preserves an existing
thread. A successful Slack receipt is a file ID, not a message timestamp.

This is deliberately not an artifact reader or a batch import API. Existing
Messaging integrations may accept more than one inbound text file or larger
outbound artifacts; the connector's one-file, 2 MiB contract still applies.
Keep those higher-level choices in the host until separately qualified. A
failed or uncertain upload is not automatically retried.

The personal WhatsApp experiment is not part of this API. Provider tests use
account-free HTTP and WebSocket fixtures. They verify delivery requests and
routing, not how official clients render each attachment.

The web provider keeps up to 16 MiB of retained file bytes per
conversation. Older rows can be evicted earlier to stay within that budget.
For multi-user hosting, check the reader's authorization before serving
`retained_attachment`, set download-only headers, and keep durable storage
in the host app.
