# WhatsApp Personal (experimental)

For the supported Meta Business API, use [WhatsApp Business](WHATSAPP.md).
This separate, disabled-by-default connector uses the unofficial linked-device
protocol via [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust).
It is not supported by WhatsApp or Meta. Check the
[WhatsApp Terms of Service](https://www.whatsapp.com/legal/terms-of-service/)
before enabling it; use only an account you own and are authorized to use.
Protocol changes may break it. There is no service or bot registration included.

## Try one private test reply

Create a private Unix directory outside your source checkout. Linux is the
first validation target; macOS runtime behavior has not been qualified.
Choose one explicitly permitted test contact, whose exact address must be a
WhatsApp phone-number JID (for example, `15551234567@s.whatsapp.net`) or a bare
LID ending in `@lid`. The connector doesn't infer aliases: if WhatsApp addresses the
same contact under another ID, that message is ignored.

```sh
umask 077
session_dir=$(mktemp -d /tmp/soulsteads-wa.XXXXXXXX)
export WHATSAPP_PERSONAL_SESSION_DIR="$(cd "$session_dir" && pwd -P)"
export WHATSAPP_PERSONAL_ALLOWED_CONTACT='15551234567@s.whatsapp.net'
export WHATSAPP_PERSONAL_ENABLE=1
cargo run --locked --features whatsapp-personal --example whatsapp_personal
```

Use the phone's **Linked devices → Link a device** to scan the QR in your private
terminal if prompted. Do not record or share the QR. Once linked, send `ping`
from the allowlisted test contact in a private chat. The example attempts at most
one quoted `pong`, then closes. A subsequent launch can use the same directory.
Unlink from the phone when done. The session database holds link credentials;
keep the directory mode 0700 and outside synced storage. Call `close()` to
stop a linked session cleanly. Do not copy a device
store from another app or run two clients against the same store.

Only live plain-text direct messages from the configured contact are exposed.
The connector skips history sync and ignores offline replay, own messages,
group messages, status, reactions and media. It reports bounded-queue
overflow; don't assume every provider event arrived, and deduplicate accepted
work in your app. Replies are tied to the connector instance that received
them and quote the original message; do not retry when delivery is uncertain.
The shared `Chat` API translates agent Markdown to WhatsApp text and uses native
typing without sending a read receipt. The provider's encryption layer may
perform normal protocol retransmission.
These fixtures do not validate live Meta account linking or delivery.
