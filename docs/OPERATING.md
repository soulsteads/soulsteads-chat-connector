# Running a connector

**[Chat Connector](../README.md)**  /  [All guides](README.md)

The connector handles provider-specific incoming events and replies. Your app
owns the lifecycle around them: authentication, allowed actions, job persistence,
and delivery recovery. Enable only the Cargo features you need; the crate does
not start an agent, register a bot, install other Soulsteads products, or require
them at runtime.

## What you need before going live

- A dedicated test bot or disposable chat and an explicit allowlist.
- Credentials held by the host, outside source control and shell history.
- A durable inbox and an installation-scoped event ID or cursor, if accepted
  work must survive a restart.
- A trusted HTTPS endpoint where a provider requires a webhook.

## From incoming event to reply

1. Admit only the people and rooms you expect. Check provider, sender ID,
   conversation ID, inbound context and requested interaction in your app.
   Use IDs, not names or words in the message.
   Authentication of a webhook or a bot connection does not authorize its
   sender to run tools.
2. Persist each accepted event before acknowledging it or advancing the
   provider cursor. Use the provider plus the installation/account and event
   ID as the deduplication key. Deliver queued work outside your webhook
   request or socket heartbeat loop. The in-memory reply handle isn't a
   portable or restart-safe envelope. For [Telegram](DEFERRED.md) and
   [Slack](SLACK.md#reply-after-a-restart), seal the destination before
   persisting the job. Other connectors need a separate recovery path if
   work can outlive the process.
3. Reply through the same connector and retained message. The reply API
   chooses the original conversation and thread from the connector's private
   routing data. For example, a handler can check both the sender and the
   conversation before letting its bot respond:
   ```rust
   use soulsteads_chat_connector::{Error, Message, Receipt, Reply};

   async fn answer(
       connector: &impl Reply,
       event: &Message,
       allowed_sender: &str,
       allowed_conversation: &str,
   ) -> Result<Option<Receipt>, Error> {
       if event.sender_id() != allowed_sender
           || event.conversation_id() != allowed_conversation
           || event.text().trim() != "ping"
       {
           return Ok(None);
       }
       connector.reply(event, "pong").await.map(Some)
   }
   ```

4. Record the result with the original job. Keep both the receipt and any
   error classification. If transmission may have occurred, reconcile before
   attempting delivery again; never post to another conversation as a fallback.

## Decide what a reply result means

For a single built-in connector **text reply**, `ReplyOutcome::classify(&result)`
helps distinguish known refusal from uncertain delivery. It is not a
classification for an attachment upload, multi-step turn, or gateway event.

| Outcome | Meaning and next step |
| --- | --- |
| `Accepted` | Provider returned a receipt; this is not a read or display receipt. |
| `NotSent` / `Rejected` | Inspect the refusal; correct the caller's configuration or request before another attempt. |
| `RateLimited` | Honor a usable delay hint and manage backoff in the host. |
| `Unknown` | Reconcile the delivery before another attempt; timeout, cancellation or malformed confirmation may not mean rejection. |

On HTTP 429, `Error::RateLimited` carries a numeric `Retry-After` header when
present, otherwise a bounded JSON delay hint (Telegram, Discord, or Matrix).
Fractional delays round up to seconds. `None` means no usable hint, not permission
to retry immediately. The connector never resends the request for you.

## Setup and limits

Grant only the privileges your scenario needs. Terminate HTTPS in your app or
a trusted proxy for webhook connectors, and preserve the exact request body
when verifying signatures. The included examples are deliberately narrow and
use an allowlisted sender; they aren't production queue implementations.

Discord reports a disconnect, lost heartbeat, or full event queue. Reconnect
with application-controlled backoff. A still-valid session can
[resume through the same connector](DISCORD.md#control-recovery-yourself);
backfilling a lost session is not supported. Matrix encrypted rooms are outside this
crate's scope. WhatsApp support targets the official Cloud API, not a
personal account through WhatsApp Web.

## Before upgrading

Run the same checks used by CI:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo test --locked --all-features --all-targets
cargo check --locked --no-default-features
cargo package --locked --all-features
bash scripts/check-consumer.sh target/package/soulsteads-chat-connector-*.crate
```

An account-free fixture verifies transport payloads and reply routing, not a
provider's current account permissions, production delivery, or the way its
official app renders a message. For a live check, use a disposable account,
an allowlisted human sender, and one harmless message. Confirm the reply
arrives in the expected conversation and that ignored senders do not get one.
