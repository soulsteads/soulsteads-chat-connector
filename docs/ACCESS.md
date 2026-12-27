# Allow rooms and interactions

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Give someone permission to do one thing, in one conversation, on one configured
connector. An authenticated event is evidence of who sent it, not permission to
run the app.

## Build a policy

1. Start with no access. An empty `AccessPolicy` denies everything.
2. Keep a separate policy for each installed bot or workspace.
3. Add positive grants using provider IDs, not names or words in a message.
4. Check the requested interaction after authenticating the actual inbound event.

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

In this example, anyone in the exact main channel may send text, but only the
named user in the named thread may issue a command. Neither grant admits an
attachment or approval.

## Choose the scope and operation

| Scope | Grants access to |
| --- | --- |
| `Main` | The top-level conversation only |
| `Thread(id)` | One exact native thread |
| `MainAndThreads` | The main chat and every thread in that same conversation |

The check uses the authenticated inbound context, not a reply-target identifier
or a route typed into chat. Unknown context never matches, including a Discord
event that does not establish the channel type. A parent channel grant does not
authorize a different conversation ID. WhatsApp Business quotes are not
threads; use the one-to-one conversation's main context.

| Interaction | What to authorize |
| --- | --- |
| `Text` | Ordinary text |
| `Attachment` | Fetching a file; check separately, even for an allowed text message |
| `Command` | A registered command, with an exact sender |
| `Approval` | The original actor and pending request, with an exact sender |

`AnyInConversation` matches only text and attachment grants. It never matches a
command or approval. The host chooses which commands exist and binds each
approval to its specific actor, conversation, and outstanding request. Never
treat ordinary text as a verified approval callback.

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
