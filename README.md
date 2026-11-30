<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hearth-dark.svg">
    <img src="docs/assets/hearth-light.svg" alt="Hearth" width="320">
  </picture>
</h1>

[![CI](https://github.com/hearth-dev/hearth/actions/workflows/ci.yml/badge.svg)](https://github.com/hearth-dev/hearth/actions/workflows/ci.yml)
[![Docs](https://github.com/hearth-dev/hearth/actions/workflows/docs.yml/badge.svg)](https://hearth.dev)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Playwright 1.64](https://img.shields.io/badge/Playwright-1.64-2ead33.svg)](https://hearth.dev/guide/playwright/)

Hearth is an open-source browser and device farm for Kubernetes. You install one Helm chart; from
then on your Playwright, Selenium and Appium tests point at one URL. Hearth starts a fresh browser
for every session, queues requests when the farm is full, grows and shrinks its pools, and keeps a
video of every session. A web UI on the same URL shows sessions live and lets you take control.

It is for teams that run end-to-end tests in CI and want their own grid: no client plugins, no
per-minute bill, and the browsers run next to the apps they test.

> Status: early, no release yet. Browsers (Playwright, CDP, Selenium), Android emulators and iOS
> simulators, the web UI, teams, limits, warm pools and recordings work today. See the
> [changelog](CHANGELOG.md).

## Get started in one line

```bash
hearth up
```

It creates a local [kind](https://kind.sigs.k8s.io) cluster, installs the chart, and prints a URL
and an API key. You need Docker, kind, Helm and kubectl. Get `hearth` from the
[releases page](https://github.com/hearth-dev/hearth/releases), or build it:
`cargo install --path crates/hearth-cli`.

```js
import { chromium } from "playwright"; // 1.64.x, to match the farm

const browser = await chromium.connect(`ws://localhost:8080/playwright/chromium?token=${KEY}`);
```

### Or let your coding agent set it up

Paste this into your coding agent (Claude Code, Codex, Cursor, Copilot, Gemini CLI, ...) in your
test project's folder. It looks around, asks you a few questions, installs Hearth and runs one of
your tests on it. Your API key never goes through the chat.

```text
Set up Hearth (open-source browser and device farm for Kubernetes, https://hearth.dev) for this
project's end-to-end tests.

1. Look first, don't ask yet: which test frameworks this project uses (Playwright and its exact
   version, Selenium, Appium), whether docker, kind, helm and kubectl are installed, and which
   Kubernetes contexts exist (`kubectl config get-contexts`).
2. Then ask me, one question at a time, with your best guess as the default:
   - A local farm on kind (`hearth up`), or an existing cluster (which context and namespace)?
   - For a cluster: how will CI reach the gateway (port-forward, Ingress host, LoadBalancer)?
   - Which browsers do the tests need (Chromium, Firefox, WebKit, Selenium Chrome/Firefox)?
3. Never ask me for an API key or token, never print one, and never write one into a file that
   is committed. Read it into an environment variable in my shell, for example
   `export HEARTH_KEY=$(hearth key)`, or tell me the command to run myself.
4. Install: for kind, run `hearth up`. For a cluster, run
   `helm show crds oci://ghcr.io/hearth-dev/charts/hearth | kubectl apply --server-side -f -` and
   `helm install hearth oci://ghcr.io/hearth-dev/charts/hearth -n hearth --create-namespace`,
   with a values file for what I chose. Show me each command before running it.
5. Check the farm: `kubectl -n hearth get browserpools` shows ready pods, and
   `curl -H "Authorization: Bearer $HEARTH_KEY" $HEARTH_URL/api/me` answers with my team.
6. Connect the tests without changing test code where possible: Playwright `connectOptions`
   (or `browserType.connect`) to `$HEARTH_URL/playwright/<engine>` with the key in an
   `Authorization: Bearer` header; Selenium `RemoteWebDriver` to `$HEARTH_URL/wd/hub` with the key
   as the basic-auth password. The client's Playwright major.minor must match a pool
   (https://hearth.dev/guide/playwright/). Read HEARTH_URL and HEARTH_KEY from the environment.
7. Run one test on the farm, show me the result, and point me to the session's recording in the
   web UI at $HEARTH_URL.
8. For CI, tell me which secret to add (HEARTH_KEY) and where, but do not add it yourself.
```

## Three ways to use it

- **Playwright**: `chromium.connect`, `firefox.connect`, `webkit.connect` and `connectOverCDP`
  from Node, Python, Java and .NET. Every session gets a whole browser in its own pod.
  See [Playwright](https://hearth.dev/guide/playwright/).
- **Selenium**: a Grid-compatible W3C endpoint at `/wd/hub` for Chrome and Firefox, with the key as
  the basic-auth password. See [Selenium](https://hearth.dev/guide/selenium/).
- **Appium**: the same `/wd/hub` serves Android emulators and iOS simulators, from `hearth-agent`
  on Macs and Linux hosts or emulator pods in the cluster. Apps are uploaded once
  (`hearth app upload app.apk`) and referenced by hash.
  See [Mobile devices](https://hearth.dev/guide/devices/).

And the **web UI**: running sessions with live view and take control, recordings, pools, app
uploads and copy-paste connect snippets. See [The web UI](https://hearth.dev/guide/ui/).

## Quick start, step by step

`hearth up` does steps 1 to 3 for a laptop. On a real cluster:

**1. Install the CRDs and the chart.**

```bash
kubectl create namespace hearth
helm show crds oci://ghcr.io/hearth-dev/charts/hearth | kubectl apply --server-side -f -
helm install hearth oci://ghcr.io/hearth-dev/charts/hearth -n hearth
```

You get two gateway replicas, the operator, a bundled Valkey and S3 store, five browser pools and a
`default` team. Browser pods take a minute to pull on first install.

**2. Get the key and reach the gateway.**

```bash
export HEARTH_KEY=$(kubectl -n hearth get secret hearth-key-default -o jsonpath='{.data.key}' | base64 -d)
kubectl -n hearth port-forward svc/hearth-gateway 8080:80 &
export HEARTH_URL=http://localhost:8080
```

For CI, expose the gateway with `gateway.ingress.*` or a `LoadBalancer`; see
[Getting started](https://hearth.dev/guide/getting-started/).

**3. Check the farm.**

```bash
hearth status        # or: kubectl -n hearth get browserpools
```

You should see your team with 0 running sessions, and every pool with `READY` browsers.

**4. Run a session.**

```bash
cd examples/playwright-node && npm install && npx playwright test --project chromium
```

**5. Watch it.** Open `$HEARTH_URL` in a browser, sign in with the key, and open the session: its
recording is there, and running sessions show live.

## Documentation

Everything is at **[hearth.dev](https://hearth.dev)**, also readable in [`docs/guide`](docs/guide/index.md):

| Guide | |
| --- | --- |
| [Getting started](docs/guide/getting-started.md) | Laptop with `hearth up`, then a real cluster with Helm |
| [Architecture](docs/guide/architecture.md) | Gateway, operator, browser pods, agents, and how a session flows |
| [Playwright](docs/guide/playwright.md), [Selenium](docs/guide/selenium.md), [Mobile devices](docs/guide/devices.md) | Connecting your tests |
| [Device agents on hosts](docs/guide/agents.md) | Macs and Linux hosts with simulators and emulators |
| [Pools and scaling](docs/guide/pools-and-scaling.md), [Teams and keys](docs/guide/teams-and-keys.md) | Sizing, queueing, limits |
| [Artifacts](docs/guide/artifacts.md), [Configuration](docs/guide/configuration.md) | Storage and every Helm value |
| [Security](docs/guide/security.md), [Operations](docs/guide/operations.md), [Troubleshooting](docs/guide/troubleshooting.md) | Running it for real |
| [HTTP API](docs/guide/api.md), [Development](docs/guide/development.md), [Testing](docs/guide/testing.md) | Reference |

Runnable clients for Playwright (Node, Python, Java, .NET), Selenium (Python, Java, Node) and
Appium (Python, WebdriverIO) are in [`examples/`](examples/README.md).

## Repository layout

| Path | What |
| --- | --- |
| `crates/hearth-gateway` | The one public endpoint: auth, queue, protocol proxies, live view, API, UI |
| `crates/hearth-operator` | Keeps pools sized to demand; publishes pools, teams, keys and agent tokens |
| `crates/hearth-node` | Runs in each browser pod: virtual screen, browser server, recording |
| `crates/hearth-agent` | Runs next to devices: Android emulators, iOS simulators, Appium, reset |
| `crates/hearth-core` | Shared model, Redis state (Lua scripts), WebSocket proxy |
| `crates/hearth-cli` | `hearth up`, `down`, `status`, `key`, `agent-token`, `app upload` |
| `ui` | The web UI; see [ui/README.md](ui/README.md) |
| `charts/hearth` | The Helm chart |
| `e2e`, `examples` | End-to-end tests and client examples |
| `docs`, `site` | The guides and the docs site |

## Contributing

Bug reports, docs fixes and features are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) and
[Development](docs/guide/development.md). Report security issues privately: [SECURITY.md](SECURITY.md).
This project follows the [Contributor Covenant](CODE_OF_CONDUCT.md).

## License

[Apache-2.0](LICENSE). Ember, the fire spirit in the logo, keeps the browsers burning.
