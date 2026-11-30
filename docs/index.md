---
title: Hearth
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
hearth up
```

That one line makes a farm on your laptop (a local [kind](https://kind.sigs.k8s.io) cluster) and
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
- **Appium**: the same `/wd/hub` serves Android emulators and iOS simulators that agents report
  from hosts, or Android emulators that run as pods. See [Mobile devices](guide/devices.md).

And a web UI on the same URL: running sessions with a live view you can take control of,
recordings, pools, app uploads and copy-paste connect snippets. See [The web UI](guide/ui.md).

## Where to go next

| I want to... | Read |
| --- | --- |
| Try it on my laptop, then install it on a cluster | [Getting started](guide/getting-started.md) |
| Understand the moving parts | [Architecture](guide/architecture.md) |
| Size pools and control cost | [Pools and scaling](guide/pools-and-scaling.md) |
| Give teams their own keys and limits | [Teams and keys](guide/teams-and-keys.md) |
| Look up a Helm value | [Configuration](guide/configuration.md) |
| Fix an error message | [Troubleshooting](guide/troubleshooting.md) |
| Call the HTTP API | [HTTP API](guide/api.md) |

All guides are listed in the [guide index](guide/index.md).

!!! note "Status"
    Hearth is early. Browsers (Playwright, CDP, Selenium), the web UI, teams, limits, warm pools
    and video work today. Device sessions work on the gateway side; the device agent
    (`hearth-agent`) is still being finished. Each guide says plainly what is not built yet.
