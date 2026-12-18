# Mattermost reaction approvals

**[Chat Connector](../README.md)**  /  [All guides](README.md)

For an action-specific approval, instruct the intended approver to react
✅ (`white_check_mark`) to approve or ❌ (`x`) to deny. The connector does
not add reactions or change server settings.

Use one authenticated `connect_with_approval_reactions` gateway to receive
ordinary messages and separate individual reaction events. These events
are not agent messages. Never turn them into inferred commands. The
regular `connect` ignores reaction events.

Call `post_reaction_approval` on the admitted human's incoming message
with a separate `Interaction::Approval` grant. Retain the pending receipt
server-side with the exact action and expiry. Find it by installation and
provider-issued post ID; `admit_approval_reaction` checks the current
approval grant and the reaction's exact post, channel and actor. The
original thread comes from the stored receipt, never from callback input.
The bot checks the actor's current user record and rejects bot accounts.

Admission yields a typed choice only. Check the event time and receipt
expiry, enforce a durable atomic first decision, and apply any separate
approval requirements before performing an action. Invalidate in-memory
pending receipts on host restart; do not recreate them from reaction IDs.
Removing a reaction
does not undo a completed decision. Do not fall back to unauthenticated
approval when a reaction is unavailable.
