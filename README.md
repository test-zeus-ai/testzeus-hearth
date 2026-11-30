# Hearth

A browser and device farm for Kubernetes. Install one chart; Playwright, Selenium and Appium runners
point at one URL. Hearth starts a fresh browser for every session, queues requests when the farm is
full, grows and shrinks the pools, and keeps a video of every session.

> Status: early. Milestone 1 (Playwright browsers on Kubernetes) is in progress. See
> [docs/DESIGN.md](docs/DESIGN.md).

## Try it on your laptop

Needs Docker, [kind](https://kind.sigs.k8s.io), Helm and kubectl.

```bash
hearth up
```

That creates a kind cluster, installs the chart, and prints a URL and an API key:

```js
import { chromium } from "playwright";
const browser = await chromium.connect(`ws://localhost:8080/playwright/chromium?token=${KEY}`);
```

Firefox and WebKit work the same way (`/playwright/firefox`, `/playwright/webkit`). Your client's
Playwright version must match the pool's `major.minor`; the farm tells you if it does not.

## Install on a cluster

```bash
helm install hearth oci://ghcr.io/hearth-dev/charts/hearth -n hearth --create-namespace
```

Pools, teams and limits are Kubernetes resources:

```bash
kubectl -n hearth get browserpools
```

## Layout

| Path | What |
| --- | --- |
| `crates/hearth-gateway` | The one public endpoint: auth, queue, protocol proxies, artifacts API |
| `crates/hearth-operator` | Keeps browser pools sized to demand; publishes pools, teams and keys |
| `crates/hearth-node` | Runs in each browser pod: browser server, screen recording, upload |
| `crates/hearth-core` | Shared model, Redis state (Lua scripts), WebSocket proxy |
| `crates/hearth-cli` | `hearth up`, `hearth key` |
| `ui` | The web UI (sessions, live view and take control, pools, apps, connect); see [ui/README.md](ui/README.md) |
| `charts/hearth` | The Helm chart |
| `e2e` | End-to-end tests against a running farm |

## Develop

```bash
cargo test --workspace
docker build --target gateway -t hearth-gateway:dev .
docker build --target operator -t hearth-operator:dev .
docker build --target browser -t hearth-browser:1.64 .
cargo run -p hearth-cli -- up --chart charts/hearth --local-images
```

## License

Apache-2.0
