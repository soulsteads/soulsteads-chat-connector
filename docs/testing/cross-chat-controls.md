# Cross-chat qualification

This page distinguishes the combined local release-candidate check, a provider
contract fixture, and a click in the official client. A fixture pass does not
prove that a hosted workspace is configured correctly.

| Chat surface | Menu and reply | Approval verification |
| --- | --- | --- |
| Mattermost | Official Mattermost 12.2.1 Chromium, actual Rust adapter for slash autocomplete, buttons, static picker, and exact thread callbacks | Actual Mattermost 12.2.1 server, normal-user REST reactions and authenticated Rust WSS intake; not a browser reaction click |
| Matrix / Element | Numbered reaction choices; no bot-registered slash menu. Stable reactions, not Element polls | Official Element Web 1.12.38 and Synapse 1.167.1 verified actual library prompt, click, matched actor, post, and exact thread. Fixtures cover denial and rejection |
| Telegram | Scoped slash registration and selection through Bot API fixture | Bot API fixture for 👍 and 👎; live qualification requires a disposable bot with administrator access in the test chat and enabled reactions |
| Discord | Guild command registration/ack tested in the native Gateway wire fixture and Fauxcord separately | Exact scoped prompt and Gateway reaction wire fixtures; no Discord account or official client |
| Slack | Signed Block Kit button/dropdown fixtures and official Block Kit rendering preview | Signed Events API wire fixture only; no Slack test workspace |
| WhatsApp Business | Cloud API button/list and signed callback fixtures | Signed Cloud API reaction wire fixture; no live test number or official app |
| Browser provider | Host-owned UI; development-only browser fixtures | Real Chromium clicks in mobile main chat and desktop thread, replay rejected |

Tool events flow through the shared presenter. ACP event kinds drive the icon
and status; raw input and output are not approved display text. The web fixture
checks typing and final output in real Chromium; non-web rendering fixtures
verify the provider-specific representations, not pixel-identical layouts.

## Run locally

```sh
cargo test --locked --all-features --all-targets
cargo build --locked --all-features --examples
python3 tests/agent_harness_stdio.py target/debug/examples/agent_harness_fixture
python3 tests/web_browser.py target/debug/examples/web_provider_fixture
python3 tests/web_approval_browser.py target/debug/examples/web_approval_fixture
```

The browser tests use Playwright and Chromium. The examples are disposable QA
tools and never execute an approved action. A real host still authenticates
actors, checks its current permission policy, and enforces durable expiry and an
atomic one-use claim before any action. Do not test production rooms or live
accounts without an explicitly authorized test destination.

For hosted-client follow-up, use one disposable operator-owned test destination
per service. Confirm discovery or rendering, click from the expected actor and
from an unauthorized second actor, prove delivery references the exact prompt and
thread where the provider has threads, then verify expired/replayed input never
runs an action. Keep tokens in the provider's secret store, not in issue text or
fixture evidence.
