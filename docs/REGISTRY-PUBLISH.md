# First crates.io publication (maintainers)

The native SDK release workflow packages and verifies GitHub release assets; it
does not publish crates.io packages. The separate **First crates.io publication**
workflow is intentionally manual, restricted to the upstream `main` branch and
version 0.3.0. Do not claim this version is available until its registry index,
archive checksum and fresh locked consumer have been verified.

## Protected upload capability (optional)

Anonymous qualification does not require a registry token or environment.
The upload job has a separate credential-scope gate. GitHub secrets may resolve
from an environment, repository or organization when names overlap. A unique
name is not a scope guarantee. The gate must get explicit `false` evidence for
administrator bypass, required-reviewer/self-review and exact main branch rules,
and complete name-only metadata proving the dedicated environment secret exists
and the same name is absent at repository scope. The current repository is
directly user-owned; a transfer or ambiguous ownership fails closed instead of
assuming organization secrets are irrelevant.

GitHub's normal workflow token may not have the `Environments: read` and
`Secrets: read` permissions required by the secret metadata endpoints, and the
environment API may omit explicit bypass evidence. The workflow cannot prove
scope in those cases and will stop after anonymous qualification, before it
schedules the protected upload. Do **not** widen job permissions, add a broader
API credential, or treat 403/404 as absence. Use the local handoff below. No
automated first publication is claimed until these checks have actually passed.

Only if the protected upload is usable, a repository administrator can configure
[GitHub environment settings](https://github.com/soulsteads/soulsteads-chat-connector/settings/environments):

- Create `crates-io-first-publish`; add a trusted required reviewer other than
  the workflow initiator, enable **Prevent self-review**, and disable
  administrator protection-rule bypass.
- Select **Selected branches and tags**, add only the branch rule `main`, and
  add no tag rule.
- Use a publisher's crates.io account to create an
  [expiring API token](https://crates.io/settings/tokens/new) with permission to
  publish a new crate, limited to `soulsteads-chat-connector` if supported for a
  first publish. Set the shortest practicable expiry. Enter it directly as
  `CHAT_CONNECTOR_FIRST_PUBLISH_TOKEN` **in this environment only**. There must
  not be a same-name repository secret. Never put its value in a command
  argument, workflow file, chat, log or pull request.

A maintainer with an existing authorized `gh` session can run
`python3 -B scripts/registry-publish-policy.py check-secret-scope` to verify only
secret-name metadata. This does not grant or override the workflow gate; it
never retrieves values and prints no names. A successful local name check does
not imply that the workflow token can perform the same check.

## Qualify, review and publish

There are two revisions to review for 0.3.0. GitHub runs the publishing
workflow from current upstream `main`. Cargo builds the original
[v0.3.0 SDK](https://github.com/soulsteads/soulsteads-chat-connector/releases/tag/v0.3.0).
Cargo embeds the checkout revision in the source archive. Even a workflow-only
commit changes those bytes. The workflow checks out the reviewed SDK in a
separate directory for both the rehearsal and any authorized upload.

| Evidence | Required value |
| --- | --- |
| SDK source | `c2e849d48042` |
| [Native run](https://github.com/soulsteads/soulsteads-chat-connector/actions/runs/52494174365) | `52494174365`, attempt `1` |
| GitHub release ID | `502169126` |
| Source crate SHA-256 | `d390704115a0…` |

1. Independently review the workflow on current upstream main and check CI for
   both the workflow and the released SDK. Use a full checkout including the
   annotated tag. Keep the release and its tag unchanged.
2. Confirm that the successful native run above still has its verified
   aggregate. Its four native jobs built the exact SDK commit on main.
   GitHub retains this artifact for seven days. If unavailable, stop and
   request a separate review of the release evidence. A new build of the
   workflow commit would produce a different source crate.
3. Run **First crates.io publication** manually on main. Set `expected_sha`
   to the full current upstream main commit for the workflow. Use version
   `0.3.0` and the native run ID and attempt above. Leave the
   **Request the protected upload** box unchecked. This default skips
   credential checks, the upload job and post-publication verification.
   The qualification job checks the public release, official GitHub artifact
   ZIP digest and all seven payload checksums. It starts with an empty Cargo
   home, fetches the full locked dependency graph including test dependencies,
   builds the tagged crate with Rust 1.100.0 and runs the offline SDK consumers.
   It compares the crate checksum before and after `cargo publish --dry-run`.
   It also confirms the crate name is unregistered. A PR rehearsal tests the
   package and consumers only. The manual main qualification is still required.
4. Review the successful qualification and checksum. For an authorized
   publication, make a fresh dispatch with the same inputs and enable
   **Request the protected upload**. Qualification runs again. Only if the separate
   credential-scope gate passes its independent metadata checks can the
   protected environment job be scheduled and approved. The upload job rechecks the exact source and
   digest with no registry credentials, then exposes the scoped token to a
   single Cargo upload step. No dependency or crate build scripts run under
   the registry credential. The final `--no-verify` upload follows the separate
   full verification of the exact same source crate.
5. The independent verification job reads the public index, compares the
   downloaded archive with the qualified digest, and runs a fresh locked
   registry consumer. A missing or ambiguous upload must be reconciled using
   this evidence before another publication attempt. Rerunning the publishing workflow is
   deliberately blocked. Reconcile the outcome before a new reviewed manual
   dispatch. Do not retry or yank automatically. Do not switch Agent Messaging to the registry until this
   proof passes.

## Local maintainer handoff if the automated scope gate cannot qualify

Use the successful **anonymous qualification** job to identify the source SHA
and checksum. A trusted maintainer must independently review the native release
aggregate, check out the qualified workflow commit on a trusted computer and
confirm it is still upstream main. The commands below leave the shell in the
detached SDK worktree. Use Rust 1.100.0 and set `EXPECTED_CRATE_SHA256` to the
qualification summary's **source crate** digest. Run in a new, isolated Cargo
session without registry credentials.

```sh
set -eu
test "$(git rev-parse HEAD)" = "$(git ls-remote https://github.com/soulsteads/soulsteads-chat-connector.git refs/heads/main | cut -f1)"
test -z "$(git status --porcelain)"
policy="$PWD/scripts/registry-publish-policy.py"
scratch=$(mktemp -d)
python3 -B "$policy" prepare-source "$scratch/sdk"
cd "$scratch/sdk"
cargo fetch --locked
cargo package --locked --all-features --registry crates-io
python3 -B "$policy" check-package target/package/soulsteads-chat-connector-0.3.0.crate
bash scripts/check-default-sdk.sh target/package/soulsteads-chat-connector-0.3.0.crate
bash scripts/check-consumer.sh target/package/soulsteads-chat-connector-0.3.0.crate
cargo publish --dry-run --locked --all-features --registry crates-io
python3 -B "$policy" check-package target/package/soulsteads-chat-connector-0.3.0.crate
python3 -B "$policy" check-unpublished
test -z "$(git status --porcelain)"
```

If any digest, source, version, or release gate differs, stop. Do not add a
secret to bypass the workflow. After the complete no-credential qualification
and maintainer approval, enter a narrowly scoped short-lived crates.io token
**interactively in a trusted local Cargo credential session** via
`cargo login --registry crates-io`, never in chat or a shell command argument.
Only then use `cargo publish --locked --all-features --no-verify --registry crates-io`
from this exact qualified checkout. Verification was already done with no
credential present. Run `cargo logout --registry crates-io` immediately after
the attempt, even on error, and revoke the token. Reconcile an uncertain
result with `python3 -B scripts/registry-publish-policy.py verify-registry` and a
fresh locked consumer using the recipe in the workflow's verification job. When
finished, return to the policy checkout and run `git worktree remove "$scratch/sdk"`
and `rmdir "$scratch"` to retire the disposable source directory.

After the first upload succeeds, revoke the expiring API token at crates.io
and remove the GitHub environment secret if one was configured. Configure [crates.io Trusted
Publishing](https://crates.io/docs/trusted-publishing) for a separately
reviewed future workflow restricted to this repository, its protected release
environment and exact versioned releases. The initial workflow cannot publish
any subsequent version.

[Full verification digests](../verification-digests.tsv) are indexed by the prefixes shown here.
