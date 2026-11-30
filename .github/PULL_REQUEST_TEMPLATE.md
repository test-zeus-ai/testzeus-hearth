## What and why

<!-- What this pull request changes, and why. Link the issue: "Fixes #123". -->

## How it was tested

<!-- Commands you ran and what you saw: unit tests, e2e on kind, a device run, docs build. -->

## Checklist

- [ ] Commits follow [Conventional Commits](https://www.conventionalcommits.org/) and are signed off (`git commit -s`)
- [ ] `make lint test` passes (or the matching commands in CONTRIBUTING.md)
- [ ] Tests added or updated; behaviour a client can see is covered in `e2e/`
- [ ] Docs in `docs/guide/` updated for anything users see (routes, values, errors, CRD fields)
- [ ] `./scripts/gen-crds.sh` run if `crates/hearth-operator/src/crd.rs` changed
- [ ] A line under `Unreleased` in `CHANGELOG.md`
