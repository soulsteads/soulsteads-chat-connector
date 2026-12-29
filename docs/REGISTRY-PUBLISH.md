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

1. Merge and independently review all release changes, including the version
   bump and this workflow. Ensure normal CI passed on the exact current main.
2. Run **Native SDK release** manually on main with the full current commit as
   `expected_sha`. Confirm the successful four-platform package and aggregate
   jobs. Use the ID and latest successful attempt of that exact run, not a PR
   workflow or an older release.
3. Run **First crates.io publication** manually on main using the same full
   SHA, version `0.3.0`, native workflow run ID and attempt. Leave the
   **Request the protected upload** box unchecked. This default skips
   credential checks, the upload job and post-publication verification.
   The anonymous
   qualification job verifies the official GitHub artifact ZIP digest and all
   seven payload checksums, re-packages the crate using pinned Rust 1.100.0,
   compares the crate digest, executes the SDK consumer checks, and runs
   `cargo publish --dry-run`. It also confirms the crate name is not registered.
4. Review the successful qualification and checksum. For an authorized
   publication, make a fresh dispatch with the same inputs and enable
   **Request the protected upload**. Qualification runs again. Only if the separate
   credential-scope gate passes its independent metadata checks can the
   protected environment job be scheduled and approved. The upload job rechecks the exact source and
   digest with no registry credentials, then exposes the scoped token to a
   single Cargo upload step. No dependency or crate build scripts run under
   the registry credential: the final `--no-verify` upload follows the separate
   full verification of the exact same source crate.
5. The independent verification job reads the public index, compares the
   downloaded archive with the qualified digest, and runs a fresh locked
   registry consumer. A missing or ambiguous upload must be reconciled using
   this evidence before another publication attempt. Rerunning the publishing workflow is
   deliberately blocked; reconcile the outcome before a new reviewed manual
   dispatch. Do not retry or yank automatically. Do not switch Agent Messaging to the registry until this
   proof passes.

## Local maintainer handoff if the automated scope gate cannot qualify

Use the successful **anonymous qualification** job's source SHA and crate
checksum as evidence, not a failed credential gate as authorization. A trusted
maintainer must independently review the exact native release aggregate and
checkout the same current main commit from the upstream repository on a trusted
computer. Confirm it is clean and still the current main SHA and that
Cargo.toml and Cargo.lock identify 0.3.0. Use Rust 1.100.0 and the qualification
summary's SHA-256 of the **source crate**, not the ZIP artifact digest. Set the
nonsecret `EXPECTED_CRATE_SHA256` environment variable to that digest. Run
these checks before entering any registry credential, in a trusted isolated
Cargo session without registry-token environment variables:

```sh
cargo package --locked --all-features --registry crates-io
python3 -B scripts/registry-publish-policy.py check-package target/package/soulsteads-chat-connector-0.3.0.crate
bash scripts/check-default-sdk.sh target/package/soulsteads-chat-connector-0.3.0.crate
bash scripts/check-consumer.sh target/package/soulsteads-chat-connector-0.3.0.crate
cargo publish --dry-run --locked --all-features --registry crates-io
python3 -B scripts/registry-publish-policy.py check-unpublished
```

If any digest, source, version, or release gate differs, stop. Do not add a
secret to bypass the workflow. After the complete no-credential qualification
and maintainer approval, enter a narrowly scoped short-lived crates.io token
**interactively in a trusted local Cargo credential session** via
`cargo login --registry crates-io`, never in chat or a shell command argument.
Only then use `cargo publish --locked --all-features --no-verify --registry crates-io`
from this exact qualified checkout; verification was already done with no
credential present. Run `cargo logout --registry crates-io` immediately after
the attempt, even on error, and revoke the token. Reconcile an uncertain
result with `python3 -B scripts/registry-publish-policy.py verify-registry` and a
fresh locked consumer using the recipe in the workflow's verification job.

After the first upload succeeds, revoke the expiring API token at crates.io
and remove the GitHub environment secret if one was configured. Configure [crates.io Trusted
Publishing](https://crates.io/docs/trusted-publishing) for a separately
reviewed future workflow restricted to this repository, its protected release
environment and exact versioned releases. The initial workflow cannot publish
any subsequent version.
