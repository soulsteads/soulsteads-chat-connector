# Discord

**[Chat Connector](../README.md)**  /  [All guides](README.md)

Start a bot that replies only to one person's direct messages. It uses Discord's
outbound Gateway connection, so there is no public webhook to host.

## Get your first reply

1. Create a dedicated test bot. Set these values privately:

   | Setting | Value |
   | --- | --- |
   | `DISCORD_BOT_TOKEN` | The test bot's token |
   | `DISCORD_BOT_USER_ID` | The bot's own Discord ID |
   | `DISCORD_ALLOWED_USER_ID` | The allowed human's Discord ID |

2. From the checkout, run:

   ```sh
   cargo run --locked --features discord --example discord
   ```

3. Send the bot a direct `ping`. Expect a `pong` reply only to the allowed user.

If a session can't be recovered, the example reports the gap and stops. See the [Discord Gateway guide](https://docs.discord.com/developers/events/gateway).

For messages in servers, explicitly choose `discord::Scope::DirectAndGuildMessages`,
enable the Message Content intent in the Discord Developer Portal, and grant
the bot access to the channels and threads it should use.

## Use it in your app

Use the managed listener to receive normalized messages. It handles heartbeats
and tries to resume a disconnected session with bounded backoff.

```rust,no_run
use soulsteads_chat_connector::{Reply, discord::{Discord, ListenerEvent, Scope}};

async fn serve(
    discord: &Discord,
    allowed_sender: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut listener = discord.listen(Scope::DirectMessages).await?;
    loop {
        match listener.next_event().await? {
            ListenerEvent::Message(message) => {
                if message.sender_id() == allowed_sender && message.text() == "ping" {
                    discord.reply(&message, "pong").await?;
                }
            }
            ListenerEvent::Gap { reason, error } => {
                eprintln!("Discord may have missed messages: {reason:?} ({error})");
                // Start from now, without pretending missed events were recovered.
                listener.start_new_session().await?;
            }
        }
    }
}
```

After a gap, call `start_new_session` only if it's acceptable to continue
without recovering missed events. One reconnect cycle makes at most four
resume attempts. It never retries a reply with an unknown delivery outcome.
Deduplicate work by bot installation and event ID in your app; Discord can
expire resume sessions and this crate doesn't shard or fetch history.

## Control recovery yourself

If you need a different recovery policy, use `Discord::connect` directly.
Read `Gateway::next_message` until it returns an error so queued events drain,
then call `Gateway::take_recovery`:

- `Recovery::Resume(mut ticket)`: call `discord.resume(&mut ticket).await`
  after your chosen backoff. Keep draining messages during replay.
  `Gateway::resume_status()` reports `Resumed` only after Discord confirms
  replay is complete.
- `Recovery::Gap`: report that events may be missing, then explicitly
  `connect` again if appropriate.
- `Recovery::Stop`: inspect the terminal error rather than reconnecting blindly.

A resume ticket is only for an in-process disconnect. It is not persisted across
an application restart.

## Native slash commands

1. Call `register_guild_command` for one explicitly configured, no-options
   catalog command in a single guild. Store Discord's returned command ID beside
   the catalog entry. This does not register global commands or remove other commands.
2. Use `connect_with_guild_commands` and read `Gateway::next_event()`. Native
   `ApplicationCommand` events remain separate from ordinary messages.
3. Check the exact registered command ID, guild, actor, and physical channel.
   Discord threads have their own channel IDs.
4. Call `acknowledge_guild_command` promptly. It sends one ephemeral response
   without mentions and does not retry.

Native slash invocation does not implement deferred responses or command
options. Buttons and static selects are supported separately as
[in-message choices](#in-message-choices), not slash-command options.

### Guild approval reactions

Use `connect_with_guild_controls(scope, guild_id, commands, approval_reactions)`
for just the guild features the host wants. Use `Gateway::next_event`:
`next_message` never presents a reaction as a chat message. This opts into
Discord's Guild Message Reactions intent; the bot needs permission to send the
prompt and add reactions in the target channel or thread.

After resolving an incoming guild message's physical channel context, call
`post_reaction_approval(&message, text, &policy)` with an exact Approval grant
for the actor and room or thread. It posts a reply without mentions and adds
✅ and ❌. Retain the returned pending prompt by its provider-issued post ID.
Use an `ApprovalReaction` event's post ID only as a lookup hint; call
`pending.admit(&reaction, &current_policy)` before interpreting it. Guild,
installation, physical channel, prompt, and original actor must all match.

The host expires prompts, atomically consumes an admitted decision once, and owns
any separate action authorization. Removes, bot reactions, unknown/custom emoji,
and pre-resume replays are not accepted. A delivery or seeding error may leave a
visible prompt without an admissible binding; do not retry it automatically.
No approval decision is executed by the library.

## In-message choices

1. Use the opt-in guild command Gateway and read `Gateway::next_event` for
   native `ComponentInteraction` events.
2. Authorize and post a `DiscordMenuSpec` with up to five buttons or 25 static
   single-select options. The menu stays in the exact channel or thread.
   A command grant does not authorize an approval menu.
3. Retain the returned `DiscordChoiceMenu` as pending host state. Its
   `authorized_choice` matches the original actor, guild, physical channel,
   exact bot post and offered value, then rechecks command or approval policy.
4. Call `acknowledge_choice` promptly for a private reply before slow work.
   The host checks expiry, deduplicates events, and atomically claims the
   pending selection once. Acknowledgment does not execute a choice.
