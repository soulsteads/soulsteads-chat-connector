# Microsoft Teams connector (preview)

Enable the optional `teams` feature. A host passes its configured public-cloud
Connector service URL, bot account ID, app ID, tenant ID, and short-lived Bot
Connector access token explicitly to `Teams::new`. The library never loads
a `.env` file or acquires an application credential. Local examples can use
environment variables for convenience; deployed apps obtain and refresh tokens
using their own credential store. Pass replacement tokens via
`set_connector_token` without replacing the connector or pending prompt handles.

- Fetch public signing keys with `TeamsSigningKeys::fetch()`. The library only
  fetches from Microsoft's pinned public-cloud metadata and key endpoints,
  without following redirects. Refresh before the cache expires.
- Use `ingest` and `admit_control` with the HTTPS request's Authorization header
  and bounded original JSON body. The adapter verifies the Microsoft Bot
  Connector RS256 signature, issuer, audience, lifetime, Teams endorsement,
  and signed service URL, then checks the configured bot and tenant. Do not
  route unverified requests to a simulator endpoint.
- Apply host access rules before using `Chat` and `Turn`. A top-level Teams
  message is a main-chat event for policy, even if it starts a reply chain. Its
  replies stay anchored to that chain. Modern thread sends
  use the authenticated containing chat/channel ID and explicitly supplied
  reply-chain root; missing or ambiguous scope is not silently redirected.
  Some legacy, meeting, and targeted/private activities are deliberately
  rejected rather than sent to a broader visible location.
- `post_control` creates static Adaptive Card choices or explicit Approve/Deny
  actions. A valid control requires an exact provider-issued prompt, actor,
  conversation, current command or approval grant, and known choice. Native
  reaction additions can indicate approval too. The host enforces expiry,
  atomic consumption across cards and reactions, and any action-specific
  authorization. The library never executes a decision.

Microsoft's [Bot Connector authentication](https://learn.microsoft.com/en-us/azure/bot-service/rest-api/bot-framework-rest-connector-authentication)
and [Teams thread routing](https://learn.microsoft.com/en-us/microsoftteams/platform/bots/how-to/conversations/agent-chat-threads)
describe these contracts. This preview doesn't install Teams apps or
transfer Teams attachments.
Use a disposable Teams tenant to qualify real auth, thread placement, typing,
native reactions, and cards before production use.

## Native slash commands (preview)

Use the same configured `TeamsSlashCommands` both when building your manifest
and when handling inbound requests. Select only the team or group-chat scopes
where you installed the bot. The command list is capped at 12 entries, and
native discovery is separate from your application's permission rules.

```rust
use soulsteads_chat::{
    commands::{CommandCatalog, CommandSpec},
    teams::{TeamsSlashCommands, TeamsSlashScope},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let entries = [CommandSpec {
        name: "reasoning",
        description: "Choose a reasoning effort",
    }];
    let commands = TeamsSlashCommands::new(
        CommandCatalog::new(&entries)?,
        &[TeamsSlashScope::GroupChat],
    )?;
    println!("{}", serde_json::to_string_pretty(&commands.manifest())?);
    Ok(())
}
```

Merge these fields into the matching existing `bots[]` entry. Keep its
`botId`, installation scopes, and any existing command lists; verify the
complete manifest against the [manifest schema](https://learn.microsoft.com/en-us/microsoft-365/extensibility/schema/root?view=m365-app-1.28)
before deploying it. The library does not install or change an app.

Pass the original request to `ingest_slash` with the signing keys and the
installation's current `AccessPolicy`. Only authenticated targeted messages
with a known catalog command and an explicit grant for the actor and context
produce a private handle. Teams inserts a bare command title; someone can
also type that same name in a targeted message, so a match does not prove a
composer selection. Deduplicate by installation and event ID before
dispatch, and don't mix private requests into shared agent history.

Call `reply_to_slash` with the private handle. It uses Microsoft's
[targeted REST route](https://learn.microsoft.com/en-us/microsoftteams/platform/agents-in-teams/targeted-messages#send-replies-using-rest-apis)
and the original actor and prompt. It never retries via a public reply, a DM,
or another destination. Don't feed targeted messages into the generic
`Turn` or menu paths. Personal chats can use the host's normal text command
path; meeting-specific slash routes are not implemented.

Loopback tests cover signed admission and the exact private REST request.
The official Teams client/tenant has not been used to verify visibility,
scope discovery, or thread behavior on this path. Keep the manifest opt-in
disabled for production until a disposable tenant check confirms both the
request and reply are invisible to a second participant.

## Local Playground

The separate `teams-playground` feature accepts anonymous activities **only**
with `Teams::playground` configured to an explicit loopback HTTP URL and port.
Use a separate server bound to loopback; this mode cannot accept or send
production credentials. Microsoft 365 Agents Playground's `msteams` channel
can show messages and cards without a tenant. A Playground card may render
after the simulator responds HTTP 202 with no resource ID. The connector
cannot create a pending approval receipt in that case and does not retry
the potentially delivered message.

See [Microsoft's local testing guide](https://learn.microsoft.com/en-us/microsoftteams/platform/concepts/build-and-test/debug).
A simulator pass does not validate app manifests, real tenant delivery, or
production file and identity policies.
