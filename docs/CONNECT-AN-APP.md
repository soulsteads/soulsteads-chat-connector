# Connect a Rust app

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Receive a message, authorize it, and send a reply without writing a separate
provider-specific reply path for every chat platform. You don't need an agent
framework, a direct provider SDK dependency, or another Soulsteads service.

The first exercise runs entirely in process. All you need is a Rust toolchain
with Cargo and a new or existing Rust application.

## 1. Add the crate

This example uses the `web` feature for a local, in-process round trip. Change
the feature to your provider when you're ready: `telegram`, `slack`,
`discord`, `mattermost`, `matrix`, or `whatsapp`. You can enable more than one.

```toml
[dependencies]
soulsteads-chat-connector = { git = "https://github.com/soulsteads/soulsteads-chat-connector", default-features = false, features = ["web"] }
tokio = { version = "1", features = ["macros", "rt"] }
```

The source repository is public. This example uses the Git dependency, not a
crates.io release. For reproducible builds, add `rev` with a reviewed commit SHA.
If your environment's Git configuration works but Cargo's Git fetch fails,
`CARGO_NET_GIT_FETCH_WITH_CLI=true cargo build` can use the normal Git client.
Never put Git or chat credentials in `Cargo.toml`.

From a reviewed Connector source checkout, the root build entry point compiles
the default provider-free Rust SDK with the locked dependency graph:

```bash
./build.sh
./build.sh --install-dir ./packages
```

The build retains Cargo's cache. The optional install requires Python 3 and
copies a versioned source `.crate` package for local use, not a CLI or a
registry publication. Provider features remain opt-in for consuming apps.

## 2. Try a complete reply flow

Paste this into `src/main.rs` and run `cargo run`. It creates an app-owned
room, admits only a known sender, and posts one Markdown reply. No keys,
server, or environment variables are needed.

```rust
use soulsteads_chat_connector::{
    Chat, Provider,
    access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
    web::WebChat,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (chat, mut inbox) = WebChat::new("support")?;
    let rules = [AccessRule {
        provider: Provider::Web,
        conversation: "support",
        context: ContextScope::Main,
        sender: SenderScope::Exact("local-user"),
        interaction: Interaction::Text,
    }];
    let policy = AccessPolicy::new(&rules);

    // In production, your web app supplies this ID from its authenticated session.
    chat.submit("local-user", "ping")?;
    let event = inbox.recv().await.expect("local message was queued");
    if policy.allows(&event, Interaction::Text) {
        let receipt = chat.respond_in_context(&event, "**Pong!**").await?;
        println!("Reply accepted: {}", receipt.message_id);
    }

    for row in chat.snapshot_after(0)?.messages {
        println!("{:?}: {}", row.role, row.text);
    }
    Ok(())
}
```

**Expected result:** a reply receipt and two transcript rows: the user's
`ping` and the assistant's `Pong!`. Nothing is posted to an external service.
A receipt confirms that this provider accepted the reply; it does not prove
that someone read it.

`WebChat` is a provider, not a web server. Your app owns login, HTTP, and
browser rendering. See the [Web provider API](WEB.md) before exposing it to browsers.

## 3. Connect a real provider

Look up the provider's intake method in its [setup guide](README.md#provider-setup).
The inbound side varies, but once you have a `Message` the shared reply code
stays the same.

| Transport | Provider |
| --- | --- |
| Poll updates | Telegram |
| Signed HTTPS webhook | Slack, WhatsApp Business |
| WebSocket | Discord, Mattermost, opt-in Slack Socket Mode |
| Incremental sync | Matrix (unencrypted rooms) |
| Host-owned in-process provider | Web chat |

Enable the feature matching the transport you choose. In particular, Slack
Socket Mode uses `slack-socket-mode`, rather than a public webhook.

**Pass credentials at construction.** Resolve secrets in your app and supply
their values to the provider constructor. For example, with `telegram` enabled:

```rust
use soulsteads_chat_connector::{Error, telegram::Telegram};

fn telegram_from_secret(bot_token: String) -> Result<Telegram, Error> {
    Telegram::new(bot_token)
}
```

The crate doesn't load `.env` or discover credentials. The host app owns
configuration, secure storage, and refresh or connector replacement. Keep
`.env` in local test/example tooling, not in the integration contract. Follow
the provider guide for any extra credentials and IDs it requires.

## Pick the right API

| API | What it does |
| --- | --- |
| `Message` | Carries the incoming text, IDs, context and original reply destination. Keep it with the connector that received it. |
| `Chat::respond_in_context` | Translates Markdown and answers on the same surface: main chat stays main, an established thread stays in that thread. |
| `Chat::respond` | Uses provider-default routing, which can start a reply thread on a main-chat event. `Reply::reply` is for plain text. |
| `Chat::indicate_typing` | Sends a native typing signal when supported. It doesn't post a message as a fallback. |
| `Turn` | Takes agent events and formats, groups, and updates tool notices. See [agent turns](TURNS.md). |
| `AttachmentChat` | Downloads incoming files and uploads replies with artifacts. See [attachments](ATTACHMENTS.md). |
| `AccessPolicy` | Checks positive grants for one installation after intake authentication. See [rooms and interactions](ACCESS.md). |

## Use typed provider and tool kinds

Use `Provider` to identify chat platforms in policies and logs. For replies,
use `event.provider()` or the connector that delivered the message, not a
platform name supplied by the user. `Provider` is non-exhaustive, so include
a fallback if you match it in your app.

Use `format::ToolKind` for a tool category you already know. If you only have
a harness's tool name, `ToolKind::from_name` maps recognized names and uses
`Other` for unknown ones. The category is for display, not authorization.

```rust
use soulsteads_chat_connector::{
    Provider,
    format::{ToolKind, ToolPreview, ToolStatus, tool_notice},
};

let notice = tool_notice(
    Provider::Web,
    ToolKind::Terminal,
    ToolStatus::Completed,
    ToolPreview::default(), // No command arguments or output.
);
println!("{}", notice.plain());
assert_eq!(ToolKind::from_name("exec_command"), ToolKind::Terminal);
```

Use `Chat::show_tool` or `Turn` when you're passing through harness tool names
and want the library to translate and deliver the notice for you.

## Handle permissions and delivery

A webhook signature or provider connection authenticates delivery, not the
sender's authority to invoke your app. Check the actual sender, room, context,
and operation before starting work or downloading a file. Keep commands and
approvals separately authorized. Pass only information the current conversation
may see to the [tool formatter](FORMATTING.md); don't pass secrets or raw logs.

A `Receipt` means the provider returned a message ID, not that somebody saw it.
If delivery is uncertain, reconcile it before retrying. For queueing,
deduplication, and restart behavior, see [Running a connector](OPERATING.md).

### Quote the exact message you answered

Pass the original, authorized inbound `Message` to
`chat.respond_quoted(&message, "Here’s the result.").await?`. If you use
`Turn`, add `.with_quoted_reply()` before feeding it agent events. This
affects only the final reply, not typing or tool updates. Ordinary replies
and their placement are unchanged.

- **Telegram, Discord, Matrix and WhatsApp Business:** the provider receives
  the exact message reference. Its client decides how to display the quote.
- **Slack and Mattermost:** the provider receives the original thread root
  and a short, escaped excerpt of the specific inbound message. A main-chat
  message starts a thread; a reply stays in its existing thread. This is an
  inline quote, not a separate nested thread or a clickable source reference.
- **Web:** the host receives `quote_source: true` and the exact `in_reply_to`
  reference. Resolve it only inside the same conversation and render incoming
  text literally. The test UI shows how; the library supplies no production UI.

Always keep the connector installation that produced the inbound message.
Do not take a destination or quoted text from model output. A rejected
reply is never resent as an unquoted message.
