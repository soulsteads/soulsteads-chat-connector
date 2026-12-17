# Telegram reaction approvals

Use a fresh, action-specific approval prompt. Tell the intended approver to
react 👍 to approve or 👎 to deny. These are Telegram's standard reactions;
an individual chat may disable them. The bot must be a chat administrator
to receive individual reaction events. Anonymous reaction counts are never
an approval. Where the reactions are unavailable, offer a separately
authenticated approval flow instead.

Use one `poll_with_approval_reactions` loop for the bot. It receives ordinary
messages and individual reaction changes. Keep approval rules separate from
text or command rules. `post_reaction_approval` binds Telegram's returned
message ID to the exact installation, conversation, topic, and requesting
actor. Retain the pending receipt server-side and use `source()` to look up
the original prompt for each reaction. Telegram's callback does not carry
a trusted thread ID; the receipt supplies it.

`admit` recognizes an added thumbs up/down on the exact pending prompt and
checks current approval policy. It never authorizes or executes a tool on its
own. Bind the receipt to a specific action on the server, reject expired
receipts and old events, and atomically consume each pending request at most
once before applying the decision. The provider event ID and event time are
available for that host bookkeeping. If pending records are not persisted,
invalidate them when the host restarts.
