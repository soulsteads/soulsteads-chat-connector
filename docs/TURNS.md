# Send an agent turn to chat

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Show a user what their agent is doing, then deliver its final result in the
same conversation. After your app admits a message, bind that connector and
original event to one `Turn`; feed it agent events rather than platform API calls.

## Present one agent turn

This example shows a running and completed tool notice, then a final answer.
The caller decides which tool previews may appear in the chat.

```rust
use soulsteads_chat_connector::{AgentEvent, Chat, Error, Message, ToolDisplay, ToolUpdate, Turn};
use soulsteads_chat_connector::format::ToolStatus;

async fn present(chat: &dyn Chat, event: &Message, answer: &str) -> Result<(), Error> {
    let mut turn = Turn::new(chat, event, ToolDisplay::default());
    let _ = turn.handle(AgentEvent::Typing).await;

    let mut started = ToolUpdate::new("call-1", "exec_command", ToolStatus::Running);
    started.command = Some("cargo test --locked"); // Approved preview, not output
    turn.handle(AgentEvent::Tool(started)).await?;
    turn.handle(AgentEvent::Tool(ToolUpdate::new(
        "call-1", "exec_command", ToolStatus::Completed,
    ))).await?;
    let delivery = turn.handle(AgentEvent::Final(answer)).await?;
    // TurnDelivery::Finished separates a confirmed reply from an activity error.
    let _ = delivery;
    Ok(())
}
```

## Track tool status and delivery

| Agent event | Expected presentation |
| --- | --- |
| A tool update with the same call ID | Updates that call rather than creating a new one |
| Different call IDs with the same explicit `repeat_group` | Grouped only when intended |
| A completed terminal call with a nonzero exit code | Failed, not completed successfully |
| `Interrupted` without a reply | Running or pending work becomes incomplete, not successful |

Reuse call IDs for updates. Only group different calls when the host chooses to
count them together.

Tool activity and final text stay in the source context: main chat stays
top-level and an existing thread keeps its original root. This differs from
using a low-level reply operation to deliberately start a new thread.

Telegram, Slack, Discord, Mattermost, and Matrix update the original activity
message. Connectors without edits send one summary at the end instead of
reposting every change. A failed or unacknowledged activity write is never
replayed, and a failed edit does not create a new notice. The same rules hold
when a caller cancels an in-flight write. The host owns receipt reconciliation.

Pages hold up to four rows, with at most 64 calls per turn. Approved command
previews show a bounded first line. Arbitrary tool input and output are off
by default and separately configurable; nothing is inferred from an adapter's
title or printed output. Only pass previews authorized for the conversation.

## Keep responsibilities separate

The crate owns delivery, rendering, and grouping. The host owns agent-protocol
event translation, permissions, user approval, work scheduling, and durable
turn state. The [connector test migration notes](testing/connector-migration.md)
record which checks are moving and which integration coverage stays with
Agent Messaging.

With the optional [web transport](WEB.md), feed raw `TextDelta` chunks to
update a single browser reply. Other connectors buffer the chunks and wait
for `Final`; an empty final body uses the buffered output.

### Long final answers

Use `turn.finish_in_parts(answer).await` **instead of** `AgentEvent::Final`
when a reply may exceed one external message. Pass `""` to use buffered
deltas. The normal `Final`, `Chat::respond`, and `Reply::reply` operations
still attempt a single reply. WebChat keeps its single streamed row; this
opt-in method returns `Unsupported` there.

The connector checks the entire answer before sending. It prefers complete
Markdown blocks and splits ordinary paragraphs at words or Unicode scalar
boundaries. It does not divide fenced code or other indivisible markup. If
safe rendering is not possible, shorten the answer or offer a file. The input
limit is 8,192 UTF-16 units, with at most 16 messages. A planning refusal
leaves the turn open and sends nothing.

Parts go sequentially to the same original context. `Finished.reply` is the
last receipt. Inspect `turn.part_receipts()` for the confirmed prefix even
on error or cancellation. After delivery starts the turn stays closed and
stops on the first failed part. A missing receipt does not prove that part
was rejected: reconcile before any further send. Receipts live only as long
as the turn; this is not crash-safe storage or automatic resume.

### From ACP v1

Enable the optional `acp` crate feature to display ACP tool progress without
rewriting its status and category mapping. For an authenticated, size-bounded
`session/update` notification, verify the session belongs to the turn, then pass
its `params.update` object directly:

```rust,ignore
turn.handle_acp_tool_update(&notification["params"]["update"], AcpToolPreview::default())
    .await?;
```

The adapter owns tool ID, status, emoji category, and provider formatting.
Sparse updates retain earlier status and category. It does not trust ACP tool
titles, raw input, raw output, or text content as previews. To include a safe
terminal command, pass reviewed text as `AcpToolPreview { command: Some(text),
..Default::default() }`. Use the separate preview fields for approved input and
output and enable them explicitly in `ToolDisplay`. The host still owns routing,
tool authorization and execution, and final or interrupted turn notification.
This feature does not depend on a specific ACP client or agent harness.
