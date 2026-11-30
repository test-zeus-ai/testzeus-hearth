# Development

How to build Hearth from source, run a farm made of your own builds, and run the tests. For how to
send changes, see
[CONTRIBUTING.md](https://github.com/hearth-dev/hearth/blob/main/CONTRIBUTING.md).

## The repository

| Path | What |
| --- | --- |
| `crates/hearth-gateway` | The public endpoint: auth, queue, protocol proxies, live view, JSON API, UI serving |
| `crates/hearth-operator` | Pool sizing; publishes pools, teams, key hashes and agent tokens |
| `crates/hearth-node` | Runs in each browser pod: virtual screen, browser server, recording, upload |
| `crates/hearth-core` | Shared model, Redis state (Lua scripts), WebSocket proxy, W3C helpers, storage |
| `crates/hearth-cli` | `hearth up`, `hearth down`, `hearth key` |
| `ui` | The web UI (React, TypeScript, Vite); see `ui/README.md` |
| `charts/hearth` | The Helm chart; `crds/` is generated from the operator's types |
| `e2e` | End-to-end tests against a running farm |
| `examples` | Small client examples per language |
| `docs`, `site` | These docs and the MkDocs site config |

## What you need

- Rust (stable, edition 2024) with `rustfmt` and `clippy`
- Docker, kind, Helm 3, kubectl
- Node.js 22 for the UI and the end-to-end tests
- Python 3 for the docs site

## Build the images

One `Dockerfile` builds every image; pick one with `--target`:

```bash
docker build --target gateway -t hearth-gateway:dev .
docker build --target operator -t hearth-operator:dev .
docker build --target browser -t hearth-browser:1.64 .
docker build --target browser-webdriver -t hearth-browser-webdriver:dev .
```

| Target | Image | Contents |
| --- | --- | --- |
| `gateway` | `hearth-gateway` | The gateway and the built web UI, on distroless |
| `operator` | `hearth-operator` | The operator, on distroless |
| `browser` | `hearth-browser:<major.minor>` | Playwright's image for `PLAYWRIGHT_VERSION` (build arg, default `1.64.1`), Xvfb, ffmpeg, xdotool and `hearth-node` |
| `browser-webdriver` | `hearth-browser-webdriver` | Debian's Chromium and chromedriver, Firefox ESR and geckodriver, Xvfb, ffmpeg and `hearth-node` |

For a browser image of another Playwright version:

```bash
docker build --target browser --build-arg PLAYWRIGHT_VERSION=1.63.0 -t hearth-browser:1.63 .
```

The Android emulator image (`hearth-android`) and `hearth-agent` are not in the repository yet.

## Run a farm from your builds

```bash
cargo run -p hearth-cli -- up --chart charts/hearth --local-images
```

`--local-images` loads your local images into kind and points the chart at them. Each image is
retagged with its content id (`dev-<id>`), so after a rebuild the pod templates change and the
operator replaces idle pods running the old build. Options:

- `--tag dev` is the tag of the gateway, operator and WebDriver images to load.
- `--playwright 1.64` is the tag of the browser image to load.
- `--set key=value` passes chart values, for example `--set storage.bundled.size=2Gi`.

Rebuild and run the same command again to upgrade the farm in place.

## Tests

### Rust

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Tests of the Redis scripts need a Redis; they run when `HEARTH_TEST_REDIS` is set:

```bash
docker run -d --rm -p 6379:6379 valkey/valkey:8.1-alpine
HEARTH_TEST_REDIS=redis://127.0.0.1:6379 cargo test --workspace
```

### CRDs

The CRDs in `charts/hearth/crds/` are generated from `crates/hearth-operator/src/crd.rs`. After
changing the types, regenerate them; CI fails if they differ:

```bash
./scripts/gen-crds.sh
```

### UI

```bash
cd ui
npm ci
npm run dev        # http://localhost:5173 with a mock gateway
npm run lint && npm run typecheck && npm test
npm run build && npm run size
npm run e2e        # Playwright against the build and the mock API
```

`HEARTH_API=http://localhost:8080 npm run dev` uses a real farm instead of the mock. See
`ui/README.md`.

### End to end

Against a farm from `hearth up` (the script reads the default team's key with `kubectl` and
creates a team limited to one session for the limit tests):

```bash
cd e2e
./run.sh                           # everything
./run.sh tests/selenium.test.mjs   # one file
```

Against any farm:

```bash
HEARTH_URL=https://hearth.example.com HEARTH_KEY=hth_... ./run.sh
```

The suite covers Playwright on all three engines (whole browser per session, video, headless,
queueing a burst, version refusal), CDP, Selenium Chrome and Firefox, the web UI's API (sign-in,
pools, live view, take control, stop), team limits and app upload. Set `HEARTH_BURST` to change
the size of the burst test.

### Docs

```bash
python3 -m venv .venv && . .venv/bin/activate
pip install -r site/requirements.txt
mkdocs serve -f site/mkdocs.yml      # http://127.0.0.1:8000
mkdocs build --strict -f site/mkdocs.yml
```

## CI and releases

- `.github/workflows/ci.yml` runs on every pull request: Rust format, clippy and tests (with a
  Valkey service), the CRD check, the UI checks and build, `helm lint`, and the end-to-end suite
  on kind with images built from the pull request.
- `.github/workflows/release.yml` runs on a `v*` tag: multi-arch images to
  `ghcr.io/<owner>/...`, the chart to `oci://ghcr.io/<owner>/charts`, and `hearth` plus
  `hearth-agent` archives for Linux (x86_64, arm64) and macOS (arm64) on the GitHub release.
- `.github/workflows/docs.yml` builds this site with `mkdocs build --strict` and publishes it to
  GitHub Pages on pushes to `main` that touch `docs/` or `site/`.
