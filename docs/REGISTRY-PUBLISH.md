# First crates.io publication (maintainers)

The native SDK release workflow packages and verifies GitHub release assets; it
does not publish crates.io packages. The separate **First crates.io publication**
workflow is intentionally manual, restricted to the upstream `main` branch and
version 0.2.1. Do not claim this version is available until its registry index,
archive checksum and fresh locked consumer have been verified.

## Prepare the protected credential

Only a repository administrator should configure the dedicated environment at
[GitHub environment settings](https://github.com/soulsteads/soulsteads-chat-connector/settings/environments).
Create `crates-io-first-publish` with all of the following protection rules:

- Add at least one trusted required reviewer and enable **Prevent self-review**.
  An authorized maintainer other than the person starting the workflow must
  review the qualified run before it receives the publishing secret.
- Disable administrator protection-rule bypass. Select **Selected branches and
  tags**, add only the branch rule `main`, and do not add any tag rule.
- After verifying those rules, use a publisher's crates.io account to create an
  [expiring API token](https://crates.io/settings/tokens/new) with permission to
  publish a new crate, limited to `soulsteads-chat-connector` if the registry
  permits that restriction for a first publish. Set the shortest practicable
  expiry. Enter the value directly as a secret named `CHAT_CONNECTOR_FIRST_PUBLISH_TOKEN`
  **in this environment**, not as a repository-wide secret. Never put it in a
  command argument, workflow file, chat, log or pull request.

The workflow checks the environment's reviewer and exact branch policy via the
GitHub API before requesting protected approval. If the environment is missing
or not configured correctly, no upload is attempted.

## Qualify, review and publish

1. Merge and independently review all release changes, including the version
   bump and this workflow. Ensure normal CI passed on the exact current main.
2. Run **Native SDK release** manually on main with the full current commit as
   `expected_sha`. Confirm the successful four-platform package and aggregate
   jobs. Use the ID and latest successful attempt of that exact run, not a PR
   workflow or an older release.
3. Run **First crates.io publication** manually on main using the same full
   SHA, version `0.2.1`, native workflow run ID and attempt. The anonymous
   qualification job verifies the official GitHub artifact ZIP digest and all
   seven payload checksums, re-packages the crate using pinned Rust 1.100.0,
   compares the crate digest, executes the SDK consumer checks, and runs
   `cargo publish --dry-run`. It also confirms the crate name is not registered.
4. Review the successful qualification and checksum before approving the
   protected environment job. The upload job rechecks the exact source and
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

After the first upload succeeds, revoke the expiring API token at crates.io
and remove the GitHub environment secret. Configure [crates.io Trusted
Publishing](https://crates.io/docs/trusted-publishing) for a separately
reviewed future workflow restricted to this repository, its protected release
environment and exact versioned releases. The initial workflow cannot publish
any subsequent version.
