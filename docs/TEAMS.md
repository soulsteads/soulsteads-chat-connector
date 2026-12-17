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
describe these contracts. This preview doesn't register or install Teams apps,
handle targeted slash-command replies, or download/upload Teams attachments.
Use a disposable Teams tenant to qualify real auth, thread placement, typing,
native reactions, and cards before production use.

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
