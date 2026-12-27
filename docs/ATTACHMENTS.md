# Send and receive files

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Receive a file from an authorized chat, process it in your own application, and
send a report back to the original conversation. The same API works for images
and ordinary files. Enable the feature for your chat app; text-only applications
can keep using `Chat` and `Reply` unchanged.

## Receive and reply

1. Authenticate the inbound event, then check its sender, conversation and
   relevant [access grants](ACCESS.md). A text grant alone does not authorize a download.
2. Inspect `message.attachment()` to see metadata before deciding whether to
   download. Fetch the file only after authorizing `Interaction::Attachment`.
3. Create an in-memory `Attachment` from bytes you have approved to share.
   Pass the original message and the same connector to the reply method.

```rust
use soulsteads_chat_connector::{Attachment, AttachmentChat, Error, Message};

async fn reply_with_report(
    chat: &dyn AttachmentChat,
    message: &Message,
    report: Vec<u8>,
) -> Result<(), Error> {
    // The host must already have checked the event and all applicable grants,
    // including Attachment before any download.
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

## Limits you should plan for

- **One file per message, at most 2 MiB.** The provider may enforce a lower limit.
- An empty caption is allowed where the connector accepts file-only events.
  Caption limits and presentation depend on the provider.
- Metadata size zero may mean the size was not reported. Treat filenames,
  MIME types and bytes as untrusted regardless of metadata.
- No arbitrary path is read by the connector. The caller supplies approved
  in-memory bytes and a display basename.

## What each provider delivers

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

## Qualification and retained files

The personal WhatsApp experiment is not part of this API. Account-free HTTP and
WebSocket fixtures verify delivery requests and routing, not rendering in an
official client. Compare both bytes and presentation in
[client-fidelity testing](testing/client-fidelity.md).

The web provider keeps up to 16 MiB of retained file bytes per
conversation. Older rows can be evicted earlier to stay within that budget.
For multi-user hosting, check the reader's authorization before serving
`retained_attachment`, set download-only headers, and keep durable storage
in the host app.
