# Contributing to Chat Connector

You’re welcome here. You don’t need to know the whole codebase or write code to help: a clear bug report, a tested example, or a documentation correction is enough.

## A good first contribution

Improve a provider guide, add a formatting example, or write a fixture for a reply, attachment, or thread. You do not need access to all chat apps.

Use the [connector setup guide](docs/CONNECT-AN-APP.md) and [test harness guide](docs/TEST-HARNESS.md). Keep fixes behind the provider-neutral API when possible.

If you’re not sure where to start, open an [issue](https://github.com/soulsteads/soulsteads-chat-connector/issues) with what you tried and what you’d like to change. For a small, obvious fix, it’s fine to open a pull request directly. For a larger design or behavior change, start a discussion in an issue before investing a lot of time.

## Send a pull request

1. Fork the repository and create a branch from `main`.
2. Keep the change focused. Include a test or docs update where it will help the next person.
3. Open a PR against `main`. Say what changed, why, and what you verified. Link the issue if there is one. A draft PR is fine, especially if you want feedback early.

Name the provider and feature. Say whether you saw it in a real client or a simulator, and use synthetic messages or redacted screenshots.

For a bug report, include the version or commit, the steps to reproduce, and what you expected instead. Use disposable data. Don’t post access tokens, private logs, or security-sensitive reproductions in a public issue; ask a maintainer how to share them privately.

## Check your change locally

Run `./validate.sh` before requesting review. Include the results and any
skipped checks in your PR. GitHub runs a short Linux check on pull requests.
Dispatch full platform and packaging workflows for release candidates.

From the repository root, run:

```sh
cargo fmt --all -- --check
cargo test --locked --all-features --all-targets
```

You don’t need to run the whole CI matrix for a first PR. If you couldn’t run a relevant check, just say which one and why. See the [CI workflow](.github/workflows/ci.yml) for the full setup. Contributions follow the repository’s [license](LICENSE).
