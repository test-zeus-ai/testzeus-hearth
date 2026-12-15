<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hearth-dark.svg">
    <img src="docs/assets/hearth-light.svg" alt="Hearth by TestZeus" width="420">
  </picture>
</h1>

[![CI](https://github.com/test-zeus-ai/testzeus-hearth/actions/workflows/ci.yml/badge.svg)](https://github.com/test-zeus-ai/testzeus-hearth/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/test-zeus-ai/testzeus-hearth?sort=semver)](https://github.com/test-zeus-ai/testzeus-hearth/releases)
[![License: Apache 2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/test-zeus-ai/testzeus-hearth/badge)](https://scorecard.dev/viewer/?uri=github.com/test-zeus-ai/testzeus-hearth)
[![Docs](https://github.com/test-zeus-ai/testzeus-hearth/actions/workflows/docs.yml/badge.svg)](https://test-zeus-ai.github.io/testzeus-hearth)
[![TestZeus](https://img.shields.io/badge/by-TestZeus-1d4ed8.svg)](https://testzeus.com)
[![Hercules](https://img.shields.io/badge/works%20with-Hercules-2563eb.svg)](https://github.com/test-zeus-ai/testzeus-hercules)
[![Playwright 1.65](https://img.shields.io/badge/Playwright-1.65-2ead33.svg)](https://test-zeus-ai.github.io/testzeus-hearth/guide/playwright/)

Hearth is an open-source browser and device farm for Kubernetes by [TestZeus](https://testzeus.com)
([docs](https://test-zeus-ai.github.io/testzeus-hearth/), [videos](docs/guide/videos.md)), the makers of
[Hercules](https://github.com/test-zeus-ai/testzeus-hercules), the open-source QA agent.
You install one Helm chart; from
then on your Playwright, Selenium and Appium tests point at one URL. Hearth starts a fresh browser
for every session, queues requests when the farm is full, grows and shrinks its pools, and keeps a
video of every session. A web UI on the same URL shows sessions live and lets you take control.

It is for teams that run end-to-end tests in CI and want their own grid: no client plugins, no
per-minute bill, and the browsers run next to the apps they test. iOS capacity grows by adding
Macs from the farm's UI with one pasted command.

Hearth sends usage telemetry to TestZeus (errors, session timing and an hourly farm snapshot,
tagged with the farm's host name and location; never keys, team names, page URLs or artifacts) so
we know who uses it and can fix what breaks; `--no-telemetry` or
`telemetry.enabled: false` turns it off. See [Telemetry](docs/guide/telemetry.md). Otherwise the
farm reaches outside your cluster only to pull its images, and a Mac or Linux host downloads
`hearth-agent` from GitHub releases when it joins.

> Status: [v0.2.3](https://github.com/test-zeus-ai/testzeus-hearth/releases/tag/v0.2.3), the latest
> release (0.x, so APIs and CRDs may still change before 1.0). Browsers (Playwright, CDP, Selenium),
> Android emulators and iOS simulators, the web UI, teams, limits, warm pools and recordings all
> work. See the [changelog](CHANGELOG.md) and the [roadmap](ROADMAP.md).

## Get started in one line

```bash
curl -fsSL https://raw.githubusercontent.com/test-zeus-ai/testzeus-hearth/main/install.sh | sh
hearth up local
```

<a href="https://github.com/user-attachments/assets/55674aaf-7c6b-4c4e-87a1-d5e9628ced14"><img src="docs/assets/videos/explainers/01-what-is-hearth.jpg" width="480" alt="Hearth, in ninety seconds (1:09)"></a><br>
<b>Hearth, in ninety seconds</b> (1:09). More in [Videos](#videos).

The first line installs `hearth` and `hearth-agent` into `~/.local/bin` after checking their
SHA-256 ([other ways to install](https://test-zeus-ai.github.io/testzeus-hearth/guide/install/)). The second creates a local
[kind](https://kind.sigs.k8s.io) cluster, installs the chart, and prints a URL and an API key; it
needs Docker, kind, Helm and kubectl (`hearth doctor` checks). `hearth up aws` and
`hearth up gcp` do the same in your cloud account.

```js
import { chromium } from "playwright"; // 1.65.x, to match the farm

const browser = await chromium.connect("ws://localhost:8080/playwright/chromium", {
  headers: { Authorization: `Bearer ${process.env.HEARTH_KEY}` }, // export HEARTH_KEY="$(hearth key)"
});
```

### Or let your coding agent set it up

Paste this into your coding agent (Claude Code, Codex, Cursor, Copilot, Gemini CLI, ...) in your
test project's folder. It looks around, asks you a few questions, installs Hearth, runs one of your
tests on it and connects itself to the farm. Your API key never goes through the chat.

```text
Set up Hearth (open-source browser and device farm for Kubernetes, https://test-zeus-ai.github.io/testzeus-hearth) for this
project's end-to-end tests. Guide: https://test-zeus-ai.github.io/testzeus-hearth/guide/coding-agents/

1. Look first, don't ask yet: which test frameworks this project uses (Playwright and its exact
   version, Selenium, Appium), whether docker, kind, helm and kubectl are installed and Docker is
   running, which Kubernetes contexts exist, and whether `hearth` is installed.
2. Install the CLI if it is missing: `curl -fsSL https://raw.githubusercontent.com/test-zeus-ai/testzeus-hearth/main/install.sh | sh` (no sudo),
   then `hearth skills install` and follow the hearth-setup skill. Run `hearth doctor`.
3. Ask me, one question at a time, with your best guess as the default:
   - Where should the farm run: on this machine (`hearth up local`), AWS (`hearth up aws`),
     GCP (`hearth up gcp`), or an existing cluster with Helm (which context)?
   - Which browsers or devices do the tests need?
   Cloud setups cost money: show me what `hearth up aws|gcp --help` says it creates and wait for
   my yes. Show me every command that changes infrastructure before you run it.
4. Never ask me for an API key or token, never print one, and never write one into a file that
   is committed. Use `export HEARTH_KEY="$(hearth key)"`, or tell me what to run myself.
5. Bring the farm up and check it: `hearth status` shows every pool READY.
6. Connect my tests through config only (hearth-connect-tests skill): read HEARTH_URL and
   HEARTH_KEY from the environment, keep local runs working, and match the Playwright client's
   major.minor to the farm. Run one test on the farm and show me its session in the web UI.
7. Register the Hearth MCP server with yourself (`hearth mcp`, see the guide) so you can read
   sessions, errors and videos when tests fail. Tell me which CI secret to add (HEARTH_KEY);
   do not add it yourself.
```

Agent skills and the MCP server are also Claude Code plugins:
`/plugin install testzeus-hearth-mcp --marketplace test-zeus-ai/testzeus-hearth` (Claude Code 2.1.275 or later). See
[Coding agents](https://test-zeus-ai.github.io/testzeus-hearth/guide/coding-agents/).

## Three ways to use it

- **Playwright**: `chromium.connect`, `firefox.connect`, `webkit.connect` and `connectOverCDP`
  from Node, Python, Java and .NET. Every session gets a whole browser in its own pod.
  See [Playwright](https://test-zeus-ai.github.io/testzeus-hearth/guide/playwright/).
- **Selenium**: a Grid-compatible W3C endpoint at `/wd/hub` for Chrome and Firefox, with the key as
  the basic-auth password. See [Selenium](https://test-zeus-ai.github.io/testzeus-hearth/guide/selenium/).
- **Appium**: the same `/wd/hub` serves Android emulators and iOS simulators, from `hearth-agent`
  on Macs and Linux hosts or emulator pods in the cluster. Apps are uploaded once
  (`hearth app upload app.apk`) and referenced by hash.
  See [Mobile devices](https://test-zeus-ai.github.io/testzeus-hearth/guide/devices/).
- **More iOS capacity = another Mac**: `hearth hosts add mac-2` (or **Hosts** in the UI) prints one
  line to paste on the Mac; `hearth hosts plan mac-2 "iPhone 17@iOS 27.2=3"` picks its simulators.
  Drain, remove and reconnect are one command each.
  See [Add a Mac](https://test-zeus-ai.github.io/testzeus-hearth/guide/hosts/).

And the **web UI**: running sessions with live view and take control, recordings, pools, app
uploads and copy-paste connect snippets. See [The web UI](https://test-zeus-ai.github.io/testzeus-hearth/guide/ui/).

## Why not Selenium Grid, Selenoid, Moon or a hosted farm?

| Tool | What it is | Where Hearth differs | Where it beats Hearth |
| --- | --- | --- | --- |
| [Selenium Grid 4](https://www.selenium.dev/documentation/grid/) | The standard open-source grid | Hearth serves the same `/wd/hub`, and adds Playwright and Appium on the same URL, with a fresh pod per session | Years in production and a large community |
| [Selenoid](https://github.com/aerokube/selenoid) | Selenium browsers in Docker containers | Its README marks it unmaintained and points to Moon | Runs on plain Docker, no cluster |
| [Moon](https://github.com/aerokube/moon) | Aerokube's farm for Kubernetes | Moon is commercial and closed-source, free up to four parallel pods. Hearth is open source with no cap | Mature, and also runs Cypress and Puppeteer |
| BrowserStack, Sauce Labs | Hosted farms | No bill per minute, and the browsers run beside your app | Real phones, old browser versions, and nobody on your team runs the grid |

## For QA agents, and Hercules

A QA agent tests your app the way a tester would: it reads a case, drives a browser or a phone,
and reports what passed and why. Hearth gives it a clean browser or device for every run, as many
in parallel as your cluster holds, inside your network, with a video of every session, names to
find them again, live view and take control for a person in the loop, and `hearth mcp` to read
failures. See [QA agents and Hercules](https://test-zeus-ai.github.io/testzeus-hearth/guide/qa-agents/).

[Hercules](https://github.com/test-zeus-ai/testzeus-hercules), the open-source QA agent by TestZeus,
has Hearth built in as its first cloud. Run a case, then run the passed run on your farm in any
engine:

```bash
echo "$HEARTH_KEY" | hercules cloud connect hearth --url http://localhost:8080
hercules cloud run <run-id> --cloud hearth --browser firefox
```

Each run is a session named after the case, with live view and a video. A ready-made case is in
[`examples/hercules`](examples/hercules/README.md).

## Videos

Short videos with a spoken walkthrough and subtitles, recorded on a real farm. Click a picture to
play one ([all of them in one place](https://github.com/test-zeus-ai/testzeus-hearth/issues/12)); [Videos](docs/guide/videos.md) has the steps to do the same on your machine.

<table>
<tr>
<td>

<a href="https://github.com/user-attachments/assets/55674aaf-7c6b-4c4e-87a1-d5e9628ced14"><img src="docs/assets/videos/explainers/01-what-is-hearth.jpg" width="400" alt="Hearth, in ninety seconds (1:09)"></a><br><b>Hearth, in ninety seconds</b> (1:09)

</td>
<td>

<a href="https://github.com/user-attachments/assets/18e950bc-f2df-45e2-9003-392bc1c90dc3"><img src="docs/assets/videos/explainers/02-how-a-session-flows.jpg" width="400" alt="How a session flows (1:19)"></a><br><b>How a session flows</b> (1:19)

</td>
</tr>
<tr>
<td>

<a href="https://github.com/user-attachments/assets/e286e081-0458-484c-8507-7e1933887647"><img src="docs/assets/videos/features/01-playwright-tests.jpg" width="400" alt="Run your Playwright tests on Hearth (1:27)"></a><br><b>Run your Playwright tests on Hearth</b> (1:27)

</td>
<td>

<a href="https://github.com/user-attachments/assets/b014706a-6a9f-401c-8ab5-7304b0b0709a"><img src="docs/assets/videos/features/02-live-view-and-take-control.jpg" width="400" alt="Watch a session live, and take control (1:07)"></a><br><b>Watch a session live, and take control</b> (1:07)

</td>
</tr>
<tr>
<td>

<a href="https://github.com/user-attachments/assets/3d55364b-c482-4776-931b-6982ad65b285"><img src="docs/assets/videos/features/03-selenium.jpg" width="400" alt="Selenium on the same URL (0:45)"></a><br><b>Selenium on the same URL</b> (0:45)

</td>
<td>

<a href="https://github.com/user-attachments/assets/39e2d16b-dd1b-488d-871c-5e5da9009704"><img src="docs/assets/videos/features/04-mobile-devices.jpg" width="400" alt="iOS simulators and Android emulators (1:06)"></a><br><b>iOS simulators and Android emulators</b> (1:06)

</td>
</tr>
<tr>
<td>

<a href="https://github.com/user-attachments/assets/1e80908a-4cde-4ee7-809f-ab8868e2b94d"><img src="docs/assets/videos/features/05-pools-queues-and-limits.jpg" width="400" alt="Pools, queues and team limits (1:12)"></a><br><b>Pools, queues and team limits</b> (1:12)

</td>
<td>

<a href="https://github.com/user-attachments/assets/d5956ff0-537c-4940-8549-a6da901008ac"><img src="docs/assets/videos/features/06-coding-agents.jpg" width="400" alt="Let your coding agent use the farm (0:56)"></a><br><b>Let your coding agent use the farm</b> (0:56)

</td>
</tr>
<tr>
<td>

<a href="https://github.com/user-attachments/assets/692a9287-9ca3-4f2e-acc3-04e9f29134c6"><img src="docs/assets/videos/features/07-hercules-qa-agent.jpg" width="400" alt="Hercules on Hearth (1:10)"></a><br><b>Hercules on Hearth</b> (1:10)

</td>
</tr>
</table>

## Quick start, step by step

`hearth up local` does steps 1 to 3 for a laptop. On a real cluster:

**1. Install the CRDs and the chart.**

```bash
kubectl create namespace hearth
helm show crds oci://ghcr.io/test-zeus-ai/charts/hearth | kubectl apply --server-side -f -
helm install hearth oci://ghcr.io/test-zeus-ai/charts/hearth -n hearth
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
[Getting started](https://test-zeus-ai.github.io/testzeus-hearth/guide/getting-started/).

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

Everything is at **[test-zeus-ai.github.io/testzeus-hearth](https://test-zeus-ai.github.io/testzeus-hearth/)**, also readable in [`docs/guide`](docs/guide/index.md):

| Guide | |
| --- | --- |
| [Install the CLI](docs/guide/install.md), [Getting started](docs/guide/getting-started.md) | The installer, a laptop with `hearth up local`, then a real cluster with Helm |
| [QA agents and Hercules](docs/guide/qa-agents.md), [Videos](docs/guide/videos.md) | What a QA agent gets from Hearth, Hercules on your farm, and narrated videos of every feature |
| [Coding agents](docs/guide/coding-agents.md) | `hearth mcp` for Claude Code, Codex, Cursor, VS Code, Gemini CLI; skills and the plugin |
| [Architecture](docs/guide/architecture.md) | Gateway, operator, browser pods, agents, and how a session flows |
| [Playwright](docs/guide/playwright.md), [Selenium](docs/guide/selenium.md), [Mobile devices](docs/guide/devices.md) | Connecting your tests |
| [Add a Mac](docs/guide/hosts.md), [Device agents on hosts](docs/guide/agents.md) | Macs and Linux hosts with simulators and emulators: one pasted line, then choose devices |
| [Pools and scaling](docs/guide/pools-and-scaling.md), [Teams and keys](docs/guide/teams-and-keys.md) | Sizing, queueing, limits |
| [Artifacts](docs/guide/artifacts.md), [Configuration](docs/guide/configuration.md) | Storage and every Helm value |
| [Security](docs/guide/security.md), [Operations](docs/guide/operations.md), [Troubleshooting](docs/guide/troubleshooting.md) | Running it for real |
| [HTTP API](docs/guide/api.md), [Development](docs/guide/development.md), [Testing](docs/guide/testing.md) | Reference |

Runnable clients for Playwright (Node, Python, Java, .NET), Selenium (Python, Java, Node) and
Appium (Python, WebdriverIO) are in [`examples/`](examples/README.md), with a
[Hercules](examples/hercules/README.md) example for QA agents.

## Repository layout

| Path | What |
| --- | --- |
| `crates/hearth-gateway` | The one public endpoint: auth, queue, protocol proxies, live view, API, UI |
| `crates/hearth-operator` | Keeps pools sized to demand; publishes pools, teams, keys and agent tokens |
| `crates/hearth-node` | Runs in each browser pod: virtual screen, browser server, recording |
| `crates/hearth-agent` | Runs next to devices: Android emulators, iOS simulators, Appium, reset |
| `crates/hearth-core` | Shared model, Redis state (Lua scripts), WebSocket proxy |
| `crates/hearth-cli` | The `hearth` command: `up`, `down`, `status`, `key`, `app upload`, `mcp`, ... |
| `ui` | The web UI; see [ui/README.md](ui/README.md) |
| `charts/hearth` | The Helm chart |
| `e2e`, `examples` | End-to-end tests and client examples |
| `docs`, `site` | The guides and the docs site |
| `plugins`, `.claude-plugin` | Claude Code plugins (the agent skills, and the MCP server) and their marketplace |
| `install.sh` | The one-line installer (served at `https://raw.githubusercontent.com/test-zeus-ai/testzeus-hearth/main/install.sh`) |

## Contributing

Bug reports, docs fixes and features are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md),
[Development](docs/guide/development.md) and, for coding agents, [AGENTS.md](AGENTS.md). `make help`
lists the build, test and lint commands. Questions go to [Discussions](SUPPORT.md); report security
issues privately: [SECURITY.md](SECURITY.md). This project follows the
[Contributor Covenant](CODE_OF_CONDUCT.md) and is run as described in [GOVERNANCE.md](GOVERNANCE.md).

## Part of TestZeus

Hearth is made by [TestZeus](https://testzeus.com), the team behind
[Hercules](https://github.com/test-zeus-ai/testzeus-hercules) ([website](https://testzeus.com/hercules)), the open-source QA agent that tests web apps,
APIs and mobile apps from plain-language cases and runs them on Hearth, BrowserStack, Sauce Labs
or TestMu AI. Hearth is Hercules's free, self-hosted farm.

## Privacy

- **The farm** sends usage telemetry to TestZeus by default: errors, session timing and an hourly
  farm snapshot. It never sends keys, team names, page URLs or artifacts. [Telemetry](docs/guide/telemetry.md)
  lists every field and how to turn it off.
- **The `hearth` CLI and its MCP server** send nothing to TestZeus. The MCP server talks only to
  the farm at `HEARTH_URL`, with the key in `HEARTH_KEY`.
- **What an agent can do through the MCP server**: run JavaScript in a farm browser
  (`browser_eval`), upload an `.apk` or `.zip` from your machine to the farm (`upload_app`), and,
  with an admin key, add or remove Mac hosts (`host_add` returns a one-time join command). The
  full list is in [Coding agents](docs/guide/coding-agents.md).
- TestZeus's privacy policy: [testzeus.com/privacy](https://testzeus.com/privacy).

## License

[Apache-2.0](LICENSE). Ember, the fire spirit in the logo, keeps the browsers burning.
