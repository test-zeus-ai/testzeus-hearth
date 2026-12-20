# AGENTS.md

Guidance for coding agents (and people) working **on** this repository. To *use* Hearth from an
agent, see [`plugins/testzeus-hearth/skills/`](plugins/testzeus-hearth/skills/) and
[docs/guide/coding-agents.md](docs/guide/coding-agents.md).

Hearth is a browser and device farm for Kubernetes: one gateway URL serves Playwright, CDP,
Selenium and Appium; an operator sizes single-use browser pods; agents on hosts serve Android
emulators and iOS simulators. Read [docs/guide/architecture.md](docs/guide/architecture.md) before
changing how components talk to each other.

## Layout

| Path | What | Language |
| --- | --- | --- |
| `crates/hearth-gateway` | The public endpoint: auth, queue, protocol proxies, live view, JSON API, serves the UI | Rust (axum) |
| `crates/hearth-operator` | Sizes pools; publishes pools, teams, key hashes, agent tokens; CRD types in `src/crd.rs` | Rust (kube) |
| `crates/hearth-node` | Runs inside each browser pod | Rust |
| `crates/hearth-agent` | Runs next to devices on hosts and in emulator pods | Rust |
| `crates/hearth-core` | Shared model, Redis state and Lua scripts, WebSocket proxy, W3C helpers | Rust |
| `crates/hearth-cli` | The `hearth` command | Rust (clap) |
| `ui` | Web UI | React, TypeScript, Vite |
| `charts/hearth` | Helm chart; `crds/` is generated | YAML |
| `e2e` | End-to-end tests against a running farm | Node test runner |
| `examples` | Client examples per language | various |
| `docs/guide`, `site` | User docs and the MkDocs config | Markdown |
| `plugins/testzeus-hearth` | Agent skills, as the Claude Code plugin submitted to Anthropic's directory: keep it to skills, icon, README and LICENSE | Markdown, JSON |
| `plugins/testzeus-hearth-mcp`, `.claude-plugin` | The MCP server plugin, and the repository's plugin marketplace | Markdown, JSON |
| `install.sh` | One-line installer (POSIX sh); `docs/install.sh` is an exact copy | sh |
| `docs/DESIGN.md` | Design record and milestones (not published on the site) | Markdown |

## Commands

`make help` lists them. The underlying commands, which CI runs:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                       # HEARTH_TEST_REDIS=redis://127.0.0.1:6379 for Redis script tests
cargo deny check
(cd ui && npm ci && npm run lint && npm run typecheck && npm test && npm run build)
helm lint charts/hearth
shellcheck -s sh install.sh && scripts/test-install.sh
mkdocs build --strict -f site/mkdocs.yml     # in a venv with site/requirements.txt
```

A whole farm from the working copy on kind (needs Docker, kind, Helm, kubectl):

```bash
make images && make up && make e2e
```

Device tests need a Mac with Xcode and an Android SDK: `cd e2e && ./run-devices.sh`.

## Conventions

- **Rust**: edition 2024, stable toolchain (`rust-toolchain.toml`). `rustfmt`, no clippy
  warnings. Errors with `anyhow::Context`; no `unwrap()`/`expect()` outside tests. Unit tests sit
  next to the code (`#[cfg(test)]`, or a sibling `*_tests.rs` included with `#[path]`).
- **Error messages are for people**: one plain sentence that says what happened and what to do.
  Gateway refusals carry a stable `code`; when you add or change one, update
  `docs/guide/troubleshooting.md`.
- **CRDs**: after changing `crates/hearth-operator/src/crd.rs`, run `./scripts/gen-crds.sh`. CI
  fails if `charts/hearth/crds` differs.
- **Helm values**: a new or renamed value goes into `docs/guide/configuration.md`.
- **Routes**: a new or changed route goes into `docs/guide/api.md`.
- **Docs**: short sentences, concrete commands, and what the user should see. Say plainly what is
  not built yet. `mkdocs build --strict` must pass.
- **Installer**: edit `install.sh`, then `cp install.sh docs/install.sh`. Keep it POSIX `sh`
  (test with `dash`). Release asset names (`hearth-<target>.tar.gz`, `SHA256SUMS`) are a contract
  with `.github/workflows/release.yml`.
- **Workflows**: pin actions to a full commit SHA with the version in a comment; set
  `permissions:` per job, least privilege; pass `${{ }}` values to `run:` through `env:`.
  Check with `actionlint`.
- **Commits**: [Conventional Commits](https://www.conventionalcommits.org/) (`feat(gateway): ...`,
  `fix:`, `docs:`, `ci:` ...), signed off (`git commit -s`). Add a line under `Unreleased` in
  `CHANGELOG.md` for user-visible changes.

## Boundaries

- Never commit API keys (`hth_...`), agent tokens, kubeconfigs or cloud credentials. Tests read
  `HEARTH_URL` and `HEARTH_KEY` from the environment.
- Security model: keys are hashed in Redis; teams are isolated (another team's objects answer
  `404`); agents and browser pods never get Redis or storage credentials; device sessions cannot
  install apps from URLs or run host commands. Keep these properties; see
  `docs/guide/security.md`.
- Vulnerabilities are reported privately ([SECURITY.md](SECURITY.md)), never in issues or PRs.
- The project is vendor-neutral open source: no company names, internal product names or private
  infrastructure in code, docs or examples.
