---
description: "Hearth by TestZeus: an open-source, self-hosted browser and device farm for Kubernetes. Run Playwright, Selenium and Appium tests on one URL, with live view and video."
title: "Hearth: open-source browser and device farm for Kubernetes"
hide:
  - navigation
---

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/hearth-dark.svg">
  <img src="assets/hearth-light.svg" alt="Hearth" width="320">
</picture>

# A browser and device farm for Kubernetes

Hearth is open source (Apache-2.0). You install one Helm chart. From then on your Playwright,
Selenium and Appium tests point at one URL. Hearth starts a fresh browser for every session, queues
requests when the farm is full, grows and shrinks its pools, and keeps a video of every session.

```bash
curl -fsSL https://raw.githubusercontent.com/test-zeus-ai/testzeus-hearth/main/install.sh | sh
hearth up local
```

The first line installs the `hearth` command ([more ways](guide/install.md)). The second makes a
farm on your laptop (a local [kind](https://kind.sigs.k8s.io) cluster) and
prints a URL and an API key. Then:

```js
import { chromium } from "playwright";

const browser = await chromium.connect(`ws://localhost:8080/playwright/chromium?token=${KEY}`);
```

## Three ways to use it

- **Playwright**: `chromium.connect`, `firefox.connect` and `webkit.connect` from Node, Python,
  Java or .NET, plus `connectOverCDP` for Chromium. Each session gets a whole browser of its own.
  See [Playwright](guide/playwright.md).
- **Selenium**: a Grid-compatible W3C endpoint at `/wd/hub` for Chrome and Firefox. See
  [Selenium](guide/selenium.md).
- **Appium**: the same `/wd/hub` serves Android emulators and iOS simulators that `hearth-agent`
  reports from hosts, or Android emulators that run as pods. See [Mobile devices](guide/devices.md).

And a web UI on the same URL: running sessions with a live view you can take control of,
recordings, pools, app uploads and copy-paste connect snippets. See [The web UI](guide/ui.md).

## Where to go next

| I want to... | Read |
| --- | --- |
| Try it on my laptop, then install it on a cluster | [Getting started](guide/getting-started.md) |
| Install, upgrade or remove the CLI | [Install the CLI](guide/install.md) |
| Run a QA agent such as [Hercules](https://github.com/test-zeus-ai/testzeus-hercules) on my own farm | [QA agents and Hercules](guide/qa-agents.md) |
| Watch short videos of every feature | [Videos](guide/videos.md) |
| Let my coding agent set it up and debug sessions | [Coding agents](guide/coding-agents.md) |
| Understand the moving parts | [Architecture](guide/architecture.md) |
| Size pools and control cost | [Pools and scaling](guide/pools-and-scaling.md) |
| Give teams their own keys and limits | [Teams and keys](guide/teams-and-keys.md) |
| Look up a Helm value | [Configuration](guide/configuration.md) |
| Fix an error message | [Troubleshooting](guide/troubleshooting.md) |
| Call the HTTP API | [HTTP API](guide/api.md) |

## From the makers of Hercules

Hearth is made by [TestZeus](https://testzeus.com). [Hercules](https://github.com/test-zeus-ai/testzeus-hercules)
([website](https://testzeus.com/hercules)), the TestZeus open-source QA agent, tests web apps,
APIs and mobile apps from plain-language cases, and Hearth is its first built-in cloud: run a
passed Hercules test on your own farm with `hercules cloud run <run> --cloud hearth`. See
[QA agents and Hercules](guide/qa-agents.md) and the [videos](guide/videos.md).

All guides are listed in the [guide index](guide/index.md).

!!! note "Status"
    The latest release is [v0.2.1](https://github.com/test-zeus-ai/testzeus-hearth/releases/tag/v0.2.1),
    0.x, so APIs and CRDs may still change before 1.0. Browsers (Playwright, CDP, Selenium), Android
    emulators and iOS simulators, the web UI, teams, limits, warm pools and recordings work today.
    Each guide says plainly what is not built yet.
