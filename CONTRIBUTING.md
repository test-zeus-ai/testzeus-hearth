# Contributing to Hearth

Thank you for helping. Hearth is a browser and device farm for Kubernetes, licensed under
AGPL-3.0. Contributions of every size are welcome: bug reports, docs fixes, examples, features.

## Before you start

- **Questions and ideas**: [Discussions](https://github.com/test-zeus-ai/testzeus-hearth/discussions).
- **Bugs**: open an issue with what you ran, what you expected, what happened, and the gateway's
  error message. Remove API keys, agent tokens and internal host names from logs you paste.
- **Features**: open an issue first for anything bigger than a small fix, so we can agree on the
  approach before you write it. [ROADMAP.md](ROADMAP.md) and `docs/DESIGN.md` describe where the
  project is going.
- **Security issues**: do not open a public issue. See [SECURITY.md](SECURITY.md).

By taking part you agree to follow our [Code of Conduct](CODE_OF_CONDUCT.md). How decisions are
made is in [GOVERNANCE.md](GOVERNANCE.md).

## Set up

You need Rust (stable; `rust-toolchain.toml` picks it), Docker, kind, Helm, kubectl, Node.js 22,
Python 3 (docs) and shellcheck. Or open the repository in the dev container
(`.devcontainer/devcontainer.json`), which has them all.

```bash
make help              # every target below, with what it runs
make build test        # Rust and UI
pre-commit install     # optional: format and lint checks on every commit
```

Coding agents working on this repository: read [AGENTS.md](AGENTS.md).

## Run everything

| What | Command |
| --- | --- |
| Rust format, clippy, cargo-deny, UI lint and types, helm lint, shellcheck | `make lint` |
| Rust and UI unit tests | `make test` (Redis script tests need `HEARTH_TEST_REDIS`, see [Development](docs/guide/development.md#rust)) |
| Images from your working copy | `make images` |
| A farm on kind from those images | `make up` |
| End-to-end tests against it | `make e2e` |
| Device tests (Mac with Xcode and an Android SDK) | `cd e2e && ./run-devices.sh` |
| The installer against a fake release | `make installer` |
| Docs site with `--strict` | `make docs` (or `make docs-serve`) |
| UI against a mock gateway | `cd ui && npm run dev` |

The commands behind each target, and the device setup, are in
[Development](https://test-zeus-ai.github.io/testzeus-hearth/guide/development/).

## Make a change

1. Fork the repository and create a branch from `main`.
2. Keep the change focused: one fix or feature per pull request.
3. Add or update tests. Unit tests live next to the code (`#[cfg(test)]`); behaviour a client can
   see belongs in `e2e/`.
4. Update the docs in `docs/guide/` when you change what users see: routes, values, error
   messages, CRD fields. If you add or rename a Helm value, update
   [Configuration](docs/guide/configuration.md).
5. If you change `crates/hearth-operator/src/crd.rs`, run `./scripts/gen-crds.sh`.
6. If you change `install.sh`, copy it to `docs/install.sh`.
7. Add a line under `Unreleased` in [CHANGELOG.md](CHANGELOG.md).

## Checks

CI runs these on every pull request (`make lint test` covers most of them):

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
(cd ui && npm run lint && npm run typecheck && npm test && npm run build)
helm lint charts/hearth
shellcheck -s sh install.sh && scripts/test-install.sh
mkdocs build --strict -f site/mkdocs.yml     # if you touched docs/
```

plus the end-to-end suite on kind, CodeQL and the OpenSSF Scorecard.

## Commits and pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`,
  `test:`, `refactor:`, `chore:`, `ci:`, `perf:`, with an optional scope such as
  `fix(gateway): ...`. Mark breaking changes with `!` (`feat(chart)!: ...`) and a
  `BREAKING CHANGE:` footer.
- **Sign off every commit** ([Developer Certificate of Origin](https://developercertificate.org/)):
  `git commit -s` adds `Signed-off-by: Your Name <you@example.com>`, which certifies you wrote the
  change or have the right to submit it under the project's license. To sign off commits you
  already made: `git rebase --signoff main`.
- Fill in the pull request template: what changed and why, and how you tested it.
- `main` is protected: every change lands through a pull request with green CI and CodeQL, one
  approval from a code owner, and resolved review threads. Pull requests are squash-merged, so the
  **PR title** becomes the commit message and must follow Conventional Commits too (a check
  enforces it). Release tags (`v*`) are created by maintainers only.
- A maintainer reviews it; changes to the security model, HTTP API, CRDs or release process need
  two approvals.

## Style

- Rust: `rustfmt`, no warnings from clippy, errors with context, no `unwrap()` outside tests.
- Error messages are for people: say what happened and what to do, in one plain sentence.
- Docs: short sentences, concrete commands, and say what the user should see. Mark anything not
  built yet as such.
- Shell: POSIX `sh` for anything users pipe into a shell; `shellcheck` clean.
- Workflows: actions pinned to a commit SHA with a version comment, least-privilege
  `permissions:`.

## License

By contributing, you agree that your contributions are licensed under the
[GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0-only).
