# Allow rooms and interactions

**[Chat Connector](../README.md)**  /  [All guides](README.md)

By default, grant no access. After authenticating the connector event, let the
host decide whether the sender may run the requested action. Keep an
`AccessPolicy` per configured installation, not one policy shared across
unrelated bots or workspaces. The rules match provider IDs, not display names.

```rust
use soulsteads_chat_connector::{
    Provider,
    access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
};

let operations = [
    AccessRule {
        provider: Provider::Slack,
        conversation: "C0123456789",
        context: ContextScope::Main,
        sender: SenderScope::AnyInConversation,
        interaction: Interaction::Text,
    },
    AccessRule {
        provider: Provider::Slack,
        conversation: "C0123456789",
        context: ContextScope::Thread("1742233445.123456"),
        sender: SenderScope::Exact("U0123456789"),
        interaction: Interaction::Command,
    },
];
let policy = AccessPolicy::new(&operations);
// For an authenticated message: policy.allows(&message, requested_interaction)
```

Choose `Main`, one exact `Thread`, or explicitly allow `MainAndThreads`
within the same conversation. Thread checks use the inbound context, not the
provider's reply-target identifier or a route typed into chat. On WhatsApp
Business, a quoted reply is not a native thread. Use the one-to-one
conversation's main context. An unknown context never matches, including on
Discord when an event alone does not establish the channel type. A grant for
a parent channel does not implicitly authorize a different conversation ID.

Treat an action and its input separately: a text grant does not grant
attachment downloads, commands, or approval. For example, check
`Interaction::Attachment` before fetching a file included in an allowed
message. Commands and approvals require an exact sender; wildcard sender
grants work only for text and attachments. The host still decides which
commands are available and must independently tie an approval to the actor,
conversation, and outstanding request. Never treat ordinary text as a
verified approval callback.

## Delivery in the inbound context

Use `Chat::respond_in_context` and
`AttachmentChat::reply_with_attachment_in_context` when a main-channel
message should get a main-channel response, and a thread response should
stay in its original thread. The original `respond` and
`reply_with_attachment` retain their existing behavior: Slack and
Mattermost can start a reply thread from a top-level message.

For Discord guild events, `resolve_context` is an opt-in authenticated
channel lookup performed outside the Gateway driver. Admit only after the
lookup confirms the channel type. Discord gives a thread its own channel ID:
allowlisting the parent channel does not grant the child channel, even if
its verified parent ID is available. Telegram forum topics and Matrix
threads are classified directly from the admitted event. WhatsApp Business
direct conversations use quoted replies, not native threads. For the web
provider, the application selects a main or thread instance after checking
its own session.
