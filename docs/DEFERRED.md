# Reply to Telegram after a restart

**[Chat Connector](../README.md)**  /  [All guides](README.md)

A job may outlive the process that received it. This example saves the authorized
reply destination for one Telegram DM, exits, and replies from a new process.
It uses no agent runtime or other Soulsteads service.

## Capture, restart, and reply

Use a dedicated bot and one private test chat. This exercise sends a real
message to that chat, so reserve the bot for the example.

1. [Set up a dedicated Telegram test bot](TELEGRAM.md). Set
   `TELEGRAM_BOT_TOKEN` and `TELEGRAM_OWNER_ID` privately in your shell. Use the
   numeric ID of the one human sender who should be allowed to trigger the bot.
   Stop other pollers and webhooks for this bot before running the example.
2. From the crate checkout, create a private job directory and a random sealing
   key. The example requires a Unix filesystem and OpenSSL for this command:

   ```sh
   umask 077
   job_dir=$(mktemp -d "${TMPDIR:-/tmp}/soulsteads-reply.XXXXXXXX")
   openssl rand -hex 32 > "$job_dir/sealing-key"
   cargo run --locked --features telegram --example telegram_deferred -- capture "$job_dir"
   ```

3. Send the bot `ping` in a private Telegram chat. Capture saves the reply
   target and exits. Later, with the same bot credentials, key, and directory,
   run a separate worker process:

   ```sh
   cargo run --locked --features telegram --example telegram_deferred -- reply "$job_dir"
   ```

   Look for **pong after restart** as a reply to your original `ping`. The app
   prints Telegram's message ID after the API accepts the reply. Use
   `respond_to_sealed` to format raw agent Markdown after a restart, or
   `reply_to_sealed` when the reply should be plain text.

## What the app owns

The sealed reply contains routing details, not the bot token, sealing key, or
message text. Sealing protects integrity, not confidentiality. Keep the target
and its random key in private storage, and use a separate key for each
installation. Store the key outside the job database in a real deployment.

## If the worker stops during delivery

The example is deliberately a one-job, one-attempt fixture. A synchronized local
attempt marker is recorded before calling Telegram, and any second attempt
from that directory is refused, even if the first worker was interrupted.

- A marker alone cannot prove that the reply was sent.
- If the worker stopped or reported an error, check the original message and
  reconcile its delivery before deciding what to do.
- Do not automatically delete the marker and retry. Use a new private
  directory for a separate demo.

A production app still needs to persist its inbox cursor, deduplicate provider
events, schedule work, and record confirmed or uncertain delivery outcomes.
Store admitted jobs and cursor progress together so a restart cannot silently
drop admitted work. This example does not promise exactly-once delivery or
provide a queue.
