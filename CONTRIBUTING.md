# Contributing to Hearth

Thank you for helping. Hearth is a browser and device farm for Kubernetes, licensed under
Apache-2.0. Contributions of every size are welcome: bug reports, docs fixes, examples, features.

## Before you start

- **Bugs**: open an issue with what you ran, what you expected, what happened, and the gateway's
  error message. Remove API keys, agent tokens and internal host names from logs you paste.
- **Features**: open an issue first for anything bigger than a small fix, so we can agree on the
  approach before you write it. `docs/DESIGN.md` describes where the project is going.
- **Security issues**: do not open a public issue. See [SECURITY.md](SECURITY.md).

By taking part you agree to follow our [Code of Conduct](CODE_OF_CONDUCT.md).

## Set up

You need Rust (stable), Docker, kind, Helm, kubectl and Node.js 22. Then:

```bash
cargo test --workspace
cd ui && npm ci && npm test && cd ..
```

To run a whole farm from your working copy on a local kind cluster, see
[Development](https://hearth.dev/guide/development/):

```bash
docker build --target gateway -t hearth-gateway:dev .
docker build --target operator -t hearth-operator:dev .
docker build --target browser -t hearth-browser:1.64 .
docker build --target browser-webdriver -t hearth-browser-webdriver:dev .
cargo run -p hearth-cli -- up --chart charts/hearth --local-images
cd e2e && ./run.sh
```

## Make a change

1. Fork the repository and create a branch from `main`.
2. Keep the change focused: one fix or feature per pull request.
3. Add or update tests. Unit tests live next to the code (`#[cfg(test)]`); behaviour a client can
   see belongs in `e2e/`.
4. Update the docs in `docs/guide/` when you change what users see: routes, values, error
   messages, CRD fields. If you add or rename a Helm value, update
   [Configuration](docs/guide/configuration.md).
5. If you change `crates/hearth-operator/src/crd.rs`, run `./scripts/gen-crds.sh`.
6. Add a line under `Unreleased` in [CHANGELOG.md](CHANGELOG.md).

## Checks

CI runs these on every pull request; run them before you push:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
(cd ui && npm run lint && npm run typecheck && npm test && npm run build)
helm lint charts/hearth
mkdocs build --strict -f site/mkdocs.yml     # if you touched docs/
```

## Commits and pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`,
  `test:`, `refactor:`, `chore:`, `ci:`, `perf:`, with an optional scope such as
  `fix(gateway): ...`.
- Describe what changed and why in the pull request, and how you tested it.

## Style

- Rust: `rustfmt`, no warnings from clippy, errors with context, no `unwrap()` outside tests.
- Error messages are for people: say what happened and what to do, in one plain sentence.
- Docs: short sentences, concrete commands, and say what the user should see. Mark anything not
  built yet as such.

## License

By contributing, you agree that your contributions are licensed under the
[Apache License 2.0](LICENSE).
