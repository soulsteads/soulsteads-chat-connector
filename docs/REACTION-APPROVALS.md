# Telegram reaction approvals

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Ask the intended person to approve or deny one specific pending action using
standard Telegram reactions: 👍 to approve, 👎 to deny.

## Before enabling approval reactions

- The bot must be a chat administrator to receive individual reaction events.
- Check that the chat permits these standard reactions.
- Anonymous reaction counts never count as approval. If reactions are
  unavailable, offer a separately authenticated approval flow instead.

## Bind the prompt and receive a decision

Use one `poll_with_approval_reactions` loop for the bot. It receives ordinary
messages and individual reaction changes. Process `batch.ordered_events()?`
when both can change the same state: it joins the two streams in numeric
Telegram update-ID order (not message ID, timestamp, or strings). Handle
`TelegramApprovalEvent::Message` and `::Reaction` in order, then persist
`batch.next_offset` only after durable processing. The existing fields remain
available for callers that handle the streams independently.

1. Keep Approval rules separate from text and command rules. Call
   `post_reaction_approval` to bind Telegram's message ID to the exact
   installation, conversation, topic, and requesting actor.
2. Retain the pending receipt server-side with its specific action. Use
   `source()` to look up the original prompt for each reaction. The receipt
   supplies the thread; Telegram's callback does not carry a trusted thread ID.
3. Call `admit` to recognize an added thumbs up/down on that exact prompt and
   check current approval policy.
4. Reject expired receipts and old events, then atomically consume the
   pending request at most once before applying its decision. Use the provider
   event ID and event time for that host bookkeeping.

Admission never authorizes or executes a tool on its own. Invalidate pending
records after host restart if they are not persisted.
