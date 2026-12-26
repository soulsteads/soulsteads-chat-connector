# WhatsApp Business

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Use Meta’s Cloud API with a WhatsApp Business Account, a registered business
phone number, and an access token with the `whatsapp_business_messaging`
permission. This Business Cloud API does not pair with a personal WhatsApp account.
The separate, opt-in [linked-device foundation](WHATSAPP-LINKED-DEVICE.md) is a source preview, not a complete adapter.

```sh
cargo run --locked --features whatsapp --example whatsapp
```

Set `WHATSAPP_ACCESS_TOKEN`, `WHATSAPP_APP_SECRET`, `WHATSAPP_VERIFY_TOKEN`,
`WHATSAPP_BUSINESS_ACCOUNT_ID`, `WHATSAPP_PHONE_NUMBER_ID`, and
`WHATSAPP_ALLOWED_SENDER` privately. The last value is the allowed contact’s
WhatsApp identity, not the business phone number. Use the contact’s business-scoped
user ID (BSUID) when Meta provides it; the connector prefers it over the
phone number. A numeric WhatsApp ID is supported when a BSUID is unavailable. Forward GET and POST on
`/whatsapp/webhook` to the example at `127.0.0.1:8788` through your trusted
HTTPS reverse proxy. Preserve the raw POST body and `X-Hub-Signature-256`
header; don't log webhook verification query strings. Configure the public
callback and the same verification token in Meta, and subscribe the app to
the account’s `messages` field.

The example only replies `pong` to `ping` from that contact. The webhook
receives incoming one-to-one text and sends contextual replies using Graph API
v26.0. It does not handle media, groups, delivery receipts, or approved templates. Meta restricts free-form
replies to the customer service window; the crate does not retry or fall back
to another recipient or message type. Use durable dedupe and queues in
production rather than the example's bounded in-memory ones.

See [WhatsApp Business Platform](https://developers.facebook.com/documentation/business-messaging/whatsapp/overview)
[business-scoped user IDs](https://developers.facebook.com/documentation/business-messaging/whatsapp/business-scoped-user-ids),
and [Meta Webhooks](https://developers.facebook.com/docs/graph-api/webhooks/getting-started/).

## Native quick-reply buttons

Pass a current `Interaction::Command` grant for the original actor and chat to `WhatsApp::reply_with_quick_buttons` to send one to three clickable buttons in a quoted reply, within Meta’s customer-service window. Pass a nonempty body (up to 1,024 UTF-16 units) and distinct single-line labels (up to 20 units). Use unique ASCII action IDs of 1–64 letters, digits, hyphens, or underscores. This is an in-chat choice, not a slash menu or an approved message template.

Save the returned `WhatsAppQuickReplyMenu` with the pending interaction. Send the exact signed POST body and `X-Hub-Signature-256` with the current policy to `WhatsApp::quick_reply_selections` for that menu; only known button IDs from the original actor and exact sent message are returned, and a revoked or text-only grant yields no selections. Selections are separate from ordinary `events` and never dispatch agent actions themselves. Still check permissions, enforce expiration and single-use where appropriate, and deduplicate event IDs across deliveries. The typed menu handle is in-memory and is not restorable by this API after restart.

See [Meta’s Cloud API reply-button example](https://www.postman.com/meta/whatsapp-business-platform/request/ne00kt6/send-reply-button). Template callbacks are not handled by this API.


## Native list picker

Use `WhatsApp::reply_with_list` for a single list of one to ten choices. It
uses the same Command grant, quoted reply, customer-service window, body requirements, and
unique 1–64 character ASCII action IDs as quick-reply buttons. Use a label of
up to 20 UTF-16 units to open the list, row titles of up to 24 units, and
optional descriptions of up to 72 units. The labels and descriptions are
single-line. `WhatsApp::list_selections` accepts only signed list-row clicks
for the exact original actor, sent message, and known row ID under current Command policy; button clicks
cannot select a list row. Apply the same host permission and replay controls.

See [Meta’s Cloud API list-message example](https://www.postman.com/meta/whatsapp-business-platform/request/r3ufenw/send-list-message).

### Native approval reactions

`reply_with_approval_reactions` requires a separate positive
`Interaction::Approval` grant for the exact original actor and conversation.
It sends a quoted text prompt asking the user to add ✅ **Approve** or ❌ **Deny**
using their app's reaction control. It does not add reactions for the user,
show buttons, or open a slash menu.

For an active prompt, pass the signed raw Webhook body and current policy to
`approval_reactions`. Only recognized additions on the exact sent prompt from
the original actor, account, and phone are returned. Removed reactions,
other kinds and competing decisions within a single delivery are ignored.
Recheck `authorized_decision` before any effect and atomically claim an
unexpired approval once. The connector does not claim, execute, or persist
approvals. Deduplicate across deliveries in the host. Visible
reactions are not a place for secrets.

See [Meta's Cloud API reaction Webhook example](https://www.postman.com/meta/whatsapp-business-platform/request/s9dccb2/received-message-with-reaction).
