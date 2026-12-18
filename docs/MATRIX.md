# Matrix

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Use a dedicated Matrix account that is already joined to a test **unencrypted**
room. Supply the HTTPS homeserver and its account access token privately.

```sh
cargo run --locked --features matrix --example matrix
```

The example reads `MATRIX_HOMESERVER`, `MATRIX_ACCESS_TOKEN`,
`MATRIX_ROOM_ID` (the internal ID beginning with `!`, not a `#` alias),
and `MATRIX_ALLOWED_USER_ID` (the user allowed to trigger a response).
Send a plain-text `ping` in the configured room; the example replies `pong`
to that event and stays in its Matrix thread, when present.
It doesn't accept invitations, join rooms, or need a public callback.

For application use, pass your explicitly permitted room IDs to
`matrix::Matrix::connect`. It authenticates with the configured server and
identifies the bot account with `whoami`. The connector receives ordinary
`m.text` events, excludes its own events and edits, and keeps the exact
room, target event, and thread root for `Reply`. The reply includes no
notification mentions.

Call `sync(None)` to start without replaying existing history, then pass the
latest opaque `next_batch` to `sync(Some(...))`. Production callers should
persist the cursor and deduplicate events after handling them. Matrix can
truncate a timeline; `limited_rooms` marks those rooms and the example stops
instead of pretending the batch was complete. The library does not backfill.

This is a connector for **unencrypted** rooms only. It checks current room
state before delivering incoming messages or sending replies; encrypted rooms
are not supported. Matrix doesn't offer an atomic plaintext send conditioned
on room state, so keep encryption disabled in rooms configured for this bot.
No device keys, encrypted media, formatting HTML, or live-client compatibility
is implied by the HTTP fixture tests.

See the [Matrix Client-Server API](https://spec.matrix.org/latest/client-server-api/).

## Native reaction choices

Use `Matrix::reply_with_choices` to send a prompt in the original room/thread with up to five numbered emoji choices. The connector pre-seeds the corresponding native reactions on the prompt. Matrix bot accounts cannot register commands in Element’s composer slash menu; these are reactions, not polls or custom slash commands.

Keep the returned `MatrixChoiceMenu` while the prompt is active, and pass it to `Matrix::sync_with_choices`. Selections are matched against the exact prompt event ID, room, original actor, and configured choice key. Encryption state is checked before sending or accepting reactions. `MatrixChoiceSync`’s normal `batch` still contains the same message and gap information; checkpoint its cursor only after handling both messages and selections. Use normal `sync` when no menus are active.

A sent prompt remains valid even if a seed could not be confirmed; check `failed_seeds` rather than re-sending the prompt. Store decisions outside the connector: check permissions, expire menus, deduplicate events, and enforce single-use where appropriate. The menu handle belongs to the current connector instance and is not recreated after restart. Visible reactions may be seen by room participants; do not use these choices to collect secrets. No choice runs a command or approves an action directly.

See the [Matrix reaction event specification](https://spec.matrix.org/latest/client-server-api/#event-annotations-and-reactions).

### Approvals

Use `reply_with_approval_reactions` for an approval prompt with ✅ **Approve**
and ❌ **Deny**. It will not post unless the original actor, room, and exact
main/thread context already have a positive `Interaction::Approval` rule.
An ordinary Command or Text grant is not enough.

When both ordinary choices and approvals are active, use a single
`sync_with_interactions` call with both kinds of handles and the current
policy. It emits typed messages, choices, and approvals in the order of
each room’s timeline, retaining room gaps and one `next_batch` cursor.
Checkpoint after all events and gaps have been handled; do not run separate
polls with a shared cursor. Existing callers using only approvals can keep
`sync_with_approval_reactions`.

Only matching reaction additions from the
original actor are candidates; redactions and other keys do not count. Call
`authorized_decision` with current policy before acting. The host must check
expiry, deduplicate by event ID, and atomically claim each approval once before
any effect. If both reactions arrive for one prompt in the same sync batch,
neither is returned, but ordinary messages and the checkpoint are unaffected.
The library deduplicates exact event IDs within a batch; the host still owns
cross-batch replay handling. Views and reads never execute a command.
