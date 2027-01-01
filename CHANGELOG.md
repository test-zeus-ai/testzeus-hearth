# Changelog

All notable changes to Hearth are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.7.0] - 2027-01-01

A session now says how it really ended, and nothing can keep one from ending. Clients connect as
before, and nothing was removed or renamed. Gateways and browser pods of 0.6.0 and 0.7.0 work
together, so an upgrade can go in any order.

One thing to know: a CDP session whose Chromium crashed is now `failed`. It used to be `done`.

### Added
- `artifactError` on a session says which of its files were lost and why, in the API, the web UI,
  `hearth session`, `hearth artifacts` and the MCP server. The session's `state` does not change: a
  test that ran well is still `done`.
- A device's agent keeps the files of a failed upload on its host for 24 hours, up to 1 GiB.

### Changed
- An upload that fails is tried three times, and given up when it stands still. It used to be tried
  once, and a browser pod could wait for it without end.
- A Chromium or WebDriver that ends while it starts is noticed at once, with its own error in the
  message. It used to take 20 to 30 seconds and say only that a port did not open.

### Fixed
- A CDP session fails with `browser exited unexpectedly (signal 11)` when its Chromium crashes. One
  that the client closed is still `done`.
- A WebDriver that hangs no longer keeps its session, its pod and the team's slot. This goes for
  `quit()`, Stop, the time limit and the idle timeout. An idle session with such a driver also
  stopped the pod's heartbeat.
- A session that is stopped while its browser or device starts stays stopped. It could come back as
  `running`, end a second time with another error, and free a slot its team still used.
- A session that hit the time limit or the idle timeout is no longer `done` because the client
  called `quit()` while its browser was closing.
- A client that leaves while its browser starts no longer leaves a pod behind that never ends.
- A lost video of a device session no longer takes the device log with it.
- The gateway answers properly when its storage fails during an upload. It used to drop the
  connection.

## [0.6.0] - 2026-12-29

Less waiting for a browser, and a gateway restart no longer cuts open sessions. Clients connect as
before, and every default stays as it is.

**Before you upgrade from 0.5.0:**
- Do it while nothing important runs. The old gateway still cuts its open sessions when it stops, one
  last time.
- To use `warmBusyPercent`, apply the new CRD first, because Helm does not update CRDs. The
  [configuration guide](docs/guide/configuration.md) has the command.

### Added
- `POST /api/pools/{name}/prepare` tells the farm that sessions are coming, and it gets browsers ready
  for them. It is optional and reserves nothing. See
  [Pools and scaling](docs/guide/pools-and-scaling.md#a-heads-up-before-the-sessions).
- `BrowserPool` takes `warmBusyPercent`: spare browsers in step with the busy ones, and none on an
  idle farm. `0`, the default, turns it off.
- `expected` in `GET /api/pools` (only when there is something to say) and the
  `hearth_pool_expected` metric: sessions announced and not started.

### Changed
- The operator sizes a browser pool within a fraction of a second when its demand grows, instead of
  at its next 3-second pass. The limit of 10 new pods per pool in 3 seconds stays.
  `operator.reactMs: 0` turns this off.
- A browser that is closing after its session no longer counts as one that is starting, so its
  replacement is made a little earlier.

### Fixed
- A stopping gateway lets its open Playwright and CDP sessions finish, for up to
  `gateway.drainSeconds`, as the docs always said. It used to leave after about 10 seconds and cut
  them.

## [0.5.0] - 2026-12-24

This release is for farms whose browsers run on nodes of their own and may reach the web only
through a proxy, and it can turn recording off for one session. Every default stays as it is.

**Before you upgrade from 0.4.0:**
- Apply the new CRD first, because Helm does not update CRDs. The
  [configuration guide](docs/guide/configuration.md) has the command.
- Check `browser.networkPolicy` in your values. A key that the documentation does not list now fails
  the upgrade.
- Update the browser images together with the gateway if you want to turn recording off.

### Added
- `BrowserPool` takes `tolerations`, so browsers can run on nodes reserved for them with a taint.
  Changing them replaces idle pods, like `nodeSelector`. The CRD changed: apply
  `charts/hearth/crds` before upgrading, because Helm does not update CRDs.
- `browser.networkPolicy.allowPublic: false` cuts browser pods off from the public internet, and
  `browser.networkPolicy.extraEgress` lists what they may reach instead, such as a proxy. The
  defaults are unchanged. A value other than true or false is refused. Names still resolve: the
  security guide says what that leaves open.
- `x-hearth-video: off` (or `?video=off`, or `hearth:options.video` for Selenium) turns the recording
  of a browser session off: it stays headed and can be watched live, but the farm records and stores
  nothing. One `off` is enough when two places disagree, and any value but `on` and `off` is refused.
  Browser images must be updated too: an older one still records, and the gateway throws the
  recording away.

### Changed
- `browser.networkPolicy` in the chart takes no other keys than the documented ones, so a misspelled
  key fails the install or upgrade instead of leaving browsers more open than you asked for.
- A file that cannot be uploaded at the end of a session no longer keeps the session's other files
  from being stored.

## [0.4.0] - 2026-12-22

This release makes busy farms faster. There is nothing to change when you upgrade from 0.3.0.

### Added
- Artifacts answer HTTP `Range` requests, so a recording can be played and searched in the web UI
  without downloading it first, and an interrupted download can resume.

### Changed
- A burst of clients no longer waits in line for browsers that are already free. A queued request
  among the first 50 now claims a pod as soon as there is one for it and for everyone ahead of it;
  before, only the first in line could claim, once per 250 ms poll. With 30 clients and 30 idle
  browsers the last client got its browser after 3.4 s, and now after about 0.1 s. When browsers
  are short, the oldest request still goes first.
- Lists of sessions, pools and hosts, and `/metrics`, read Redis in batches instead of once per
  item.
- The web UI is sent compressed (Brotli or gzip): 96 kB instead of 356 kB of text on first load.
- The gateway, browser pods and agents send small WebSocket and WebDriver messages at once
  (`TCP_NODELAY`).

### Fixed
- A device that reported again and was claimed while the gateway was removing silent devices could
  be marked offline during its session, and then handed out twice. The check is now one step.

## [0.3.0] - 2026-12-20

This release changes how the Claude Code plugin is installed and configured. Uninstall the old
`hearth@testzeus-hearth` plugin and install `testzeus-hearth-mcp` (see below).

### Changed
- The Claude Code plugin is now two plugins: `testzeus-hearth` (the skills only, for Anthropic's
  directory) and `testzeus-hearth-mcp` (the MCP server, which installs the skills too). Install
  `/plugin install testzeus-hearth-mcp --marketplace test-zeus-ai/testzeus-hearth`; uninstall the
  old `hearth@testzeus-hearth` first. The MCP plugin asks for the farm URL and API key in its
  settings (the key goes to Claude Code's credential store) and no longer reads `HEARTH_KEY` from
  your shell. Leave the key empty for a local farm.
- The skills moved to `plugins/testzeus-hearth/skills/`. They now use `hearth sessions`,
  `hearth session`, `hearth artifacts` and `hearth doctor` instead of `curl` with the key, and
  point to the install guide instead of piping the installer into a shell.
- `hearth mcp` starts without an API key, so MCP clients and directories can list its tools; each
  tool call then says how to set `HEARTH_KEY`. A bad `HEARTH_URL` still stops it.
- Every MCP tool has a title and read-only, destructive and open-world hints.

### Added
- A Privacy section in the README, and a plugin icon and directory listing links.
- Releases include `hearth-mcp-darwin.mcpb`, the MCP server as an MCP Bundle for Claude Desktop
  on macOS (beta), and publish the server to the official MCP Registry as
  `io.github.test-zeus-ai/hearth`.

### Dependencies
- `tokio` 1.54.2, `hyper` 1.13.1, `hyper-util` 0.1.22, `redis` 1.8.5, `rand` 0.10.5, `rustls`
  0.23.49 and `rmcp` 3.13.0 ([#49](https://github.com/test-zeus-ai/testzeus-hearth/pull/49));
  `vite` 8.4.2, `ws` 8.23.2 and other web UI updates
  ([#50](https://github.com/test-zeus-ai/testzeus-hearth/pull/50)); `selenium-webdriver` 4.55.0
  for the e2e suite ([#48](https://github.com/test-zeus-ai/testzeus-hearth/pull/48)); CodeQL
  actions 4.39.6 ([#51](https://github.com/test-zeus-ai/testzeus-hearth/pull/51)).

## [0.2.3] - 2026-12-12

### Changed
- Dependency updates: `http` 1.6.0, `kube` 5.3.0, `rustls` 0.23.48, `ureq` 3.6.0, `rmcp` 3.12.1,
  and `serde` 1.0.230 (1.0.229 was yanked); `vite` 8.4.1 and `@vitejs/plugin-react` 6.3.1 for
  the web UI. ([#43](https://github.com/test-zeus-ai/testzeus-hearth/pull/43))

## [0.2.2] - 2026-12-08

### Fixed
- A device session whose `release` call never reached the device's agent (a network blip, a
  gateway restart) no longer leaves the device busy for good, still recording, without its video
  and never reset. The heartbeat reply now tells the agent which ended sessions it still holds,
  and the agent uploads the video and log and resets the device. A session a gateway stopped
  ending half way is finished after 10 minutes.
  ([#38](https://github.com/test-zeus-ai/testzeus-hearth/issues/38))
- The docs site's social preview image shows the Apache-2.0 licence (it still said AGPL-3.0).

## [0.2.1] - 2026-12-02

### Changed
- Hearth is licensed under **Apache-2.0** again (it was AGPL-3.0-only in 0.1.0 and 0.2.0). Use,
  modify and redistribute it, including in closed-source and hosted products, under the Apache
  License 2.0's terms; a `NOTICE` file names TestZeus.

## [0.2.0] - 2026-12-02

### Added
- Usage telemetry to TestZeus's Sentry: errors and panics, session allocation traces and an hourly
  farm snapshot (pool engines and versions, device models, host OS and size, team and session
  counts). Records say whose farm it is: a random farm id, the farm's host name, the sender's
  location, teams as hashes, and the organization and contact from `telemetry.organization` /
  `telemetry.contact` (`hearth up --org --contact`). No keys, team names, page URLs or artifacts. Turn it off with
  `telemetry.enabled: false`, `hearth up --no-telemetry`, `HEARTH_TELEMETRY=off` or
  `DO_NOT_TRACK=1`; Mac agents follow the farm's setting. `telemetry.dsn` sends it to your own
  Sentry instead. See [Telemetry](docs/guide/telemetry.md).

## [0.1.0] - 2026-12-02

### Changed
- Hearth is now TestZeus Hearth (`github.com/test-zeus-ai/testzeus-hearth`, website
  https://test-zeus-ai.github.io/testzeus-hearth/) and is licensed under **AGPL-3.0-only**. The CRD
  group is `hearth.testzeus.com`, images and the chart live under `ghcr.io/test-zeus-ai`, and the
  web UI uses the TestZeus look, with a blue-flame Ember.
- The default browser pools run Playwright 1.65 (was 1.64). Use a 1.65.x client, or add a pool
  for your version.

### Added (QA agents)
- Guide: [QA agents and Hercules](docs/guide/qa-agents.md), what a QA agent gets from Hearth and how
  [Hercules](https://github.com/test-zeus-ai/testzeus-hercules) runs its tests on your farm; the
  `examples/hercules` example; feature and explainer videos ([Videos](docs/guide/videos.md)).

### Added (session names)
- Name a session, e.g. after the test case: `x-hearth-name` header or `?name=` for Playwright and
  CDP, `hearth:options.name` for Selenium and Appium. Shown in the UI, the CLI and `hearth mcp`;
  `GET /api/sessions?name=` finds them.

### Added (hosts: Macs and device machines managed from the farm)
- Add a Mac in two steps: **Hosts → Add a Mac** in the UI (or `hearth hosts add`) gives a
  one-line command to paste on the Mac. It installs `hearth-agent`, joins with a one-time code
  (works once, for an hour), and starts the agent as a login service. Then choose which
  simulators or emulators the Mac runs; the agent creates and removes them to match, and busy
  devices finish their session first.
- The farm checks plans against what the Mac really has (installed iOS runtimes, simulator
  types, Android virtual devices) and its cores and memory, and explains a plan that does not
  fit.
- Drain (finish running sessions, take no new ones), resume, reconnect with a new code, and
  remove (revokes the host's token). Hosts show whether the farm can reach the agent.
- `hearth-agent join`, `hearth-agent uninstall`; `GET /join.sh`; the `/api/hosts` API.
- Pools report `oldestWaitSecs`, so a pool short of devices is visible.
- Teams have `admin`; only admin teams manage hosts. The chart's `default` team is an admin.

### Upgrade notes
- `helm upgrade --reuse-values` keeps your old `teams` list, so no team is an admin after the
  upgrade. Set one: `--set 'teams[0].name=default' --set 'teams[0].admin=true'` (or
  `hearth keys create <team> --admin`). Apply the updated CRDs first
  (`helm show crds <chart> | kubectl apply -f -`; `hearth up` does this for you).
- Hosts listed under `agents:` keep working unchanged and show up on the Hosts page, read-only.

### Added (install, coding agents, project)
- One-line installer: `curl -fsSL https://raw.githubusercontent.com/test-zeus-ai/testzeus-hearth/main/install.sh | sh` installs `hearth` and
  `hearth-agent` after checking the archive against the release's `SHA256SUMS`. Releases also
  publish a macOS x86_64 archive, `install.sh` and `SHA256SUMS`.
- Agent skills in `skills/` (`hearth-setup`, `hearth-connect-tests`, `hearth-debug-session`,
  `hearth-devices`), and the repository as a Claude Code plugin marketplace with the skills and
  the `hearth mcp` server.
- Guides: Install the CLI, Coding agents.
- Project: `AGENTS.md`, `GOVERNANCE.md`, `MAINTAINERS.md`, `ROADMAP.md`, `SUPPORT.md`, issue
  forms, a pull request template, CODEOWNERS, Dependabot, CodeQL, OpenSSF Scorecard, cargo-deny,
  actions pinned to commit SHAs, a `Makefile`, a dev container and pre-commit hooks.

### Changed (dependencies)
- Rust: prometheus-client 0.26, tower-http 0.7, rand 0.10, toml 1, sha2 0.11.
  Images: the UI build stage on Node 24 LTS (the Android image stays on Ubuntu 24.04 LTS).
- e2e and the Appium Node example: WebdriverIO 10, selenium-webdriver 4.54, ws 8.23, and a fixed
  minimatch under archiver; `npm audit` reports no vulnerabilities.
- GitHub Actions pinned to their latest major versions.

### Fixed (found while recording the videos)
- Take control dropped `_` and most other symbols (a password like `secret_sauce` arrived wrong).
  The UI now sends typed characters as text, and the pod maps every printable ASCII character.
- Recordings were fragmented MP4s whose length players could not read (a 26-second session showed
  as 0:03 and could not be seeked). The pod now rewrites them as a plain MP4 when the session ends.
- `GET /api/sessions` applied `limit` before `state` and `name`, so `?state=failed&limit=3` missed
  older failed sessions. Filters now apply first (also `hearth sessions --state` and the MCP
  `list_sessions` tool).
- The session page stopped refreshing as soon as a session ended, so a device log that arrives a
  few seconds after the video only showed after a reload.
- The UI showed a duration like "498925h 23m" for a session that failed before it started.
- `hearth status` columns no longer drift for long device names.
- `hearth mcp` session lists include each session's page (`webUi`), so agents link to real pages.
- Playwright Test sends `headless: true` unless told otherwise, so its farm sessions had no video
  and an empty live view. The example, the guide and the `hearth-connect-tests` skill now set
  `headless: false`.

### Fixed (correctness review)
- One atomic end-of-session path; a team slot is freed exactly once.
- Pods drained mid-session keep their session until it ends.
- Device start survives a client hanging up; no leaked devices or slots.
- Pods that miss heartbeats rejoin; resetting devices are not mistaken for dead pods.
- WebDriver sessions honour the maximum duration.
- W3C commands on an existing session accept the session id alone (many clients send the key
  only on new session).

What the first release includes:

### Playwright browsers on Kubernetes (M1)

- `hearth-gateway`: one URL for every client. API keys as bearer token, basic-auth password,
  `x-hearth-key` header or `?token=`.
- Playwright's remote protocol at `/playwright/{chromium,firefox,webkit}` for Node, Python, Java
  and .NET clients; the pool is picked from the client's Playwright `major.minor`, and a version
  with no pool is refused with a clear message before the WebSocket opens.
- CDP at `/cdp/chromium` for `connectOverCDP`.
- One session per browser pod, taken from a warm pool and deleted afterwards.
- Launch options through `x-playwright-launch-options`; headed on a virtual screen by default,
  `headless: true` honoured.
- A fair first-come, first-served queue per pool with a queue timeout (`429 pool_busy` with
  `Retry-After`), and per-team session limits (`429 team_limit`).
- `hearth-operator`: `BrowserPool` and `Team` custom resources; warm pods plus one per queued
  request, capped by `maxSessions`; idle pods above `warm` removed after `scaleDownDelaySeconds`;
  pods made from an older template replaced when idle.
- `hearth-node`: Xvfb, Playwright's server or a WebDriver, H.264 screen recording uploaded as
  `video.mp4` to S3-compatible storage.
- Maximum session duration per pool (`maxSessionSeconds`) for Playwright and CDP sessions.
- Helm chart with bundled Valkey and SeaweedFS, five default pools, a `default` team with a
  generated key, NetworkPolicies that keep browsers off private networks, and an optional Ingress.
- `hearth up`, `hearth down` and `hearth key` for a local farm on kind.
- Prometheus metrics `hearth_sessions_total` and `hearth_queue_wait_seconds`; `/healthz` and
  `/readyz`; graceful drain of open sessions on gateway shutdown.

### Selenium (M2)

- A Selenium Grid compatible W3C endpoint at `/wd/hub` and at the root, for Chrome (Chromium) and
  Firefox (ESR), in `webdriver` pools.
- `hearth:options.pool` to pick a pool; W3C error bodies; `/wd/hub/status`.
- Idle timeout for WebDriver sessions (5 minutes).

### Live view, take control and the web UI (M3)

- MJPEG live view of any running session (`/api/sessions/{id}/live`) and take control over a
  WebSocket (`/api/sessions/{id}/control`): mouse, keyboard and text for browsers.
- Stop a running session from the UI or the API.
- The web UI, served by the gateway: sign-in with a key (HttpOnly cookie), sessions with
  filters and live thumbnails, session detail with live view, take control and recording playback,
  pools, app uploads, and connect snippets for every pool and language.
- JSON API: `/api/me`, `/api/pools`, `/api/sessions`, artifacts download.

### Android devices (M4)

- `hearth-agent`: runs Android emulators on macOS or Linux hosts, one Appium (UiAutomator2) per
  device, clean Quick Boot snapshot between sessions, `screenrecord` video and `logcat` device log,
  MJPEG live view. Configured with a TOML file; device ids `<host>-<pool>-<n>`.
- `DevicePool` custom resource; device pools from agents on hosts or, for Android, emulator pods
  run by the operator on nodes with `/dev/kvm` (`android` image target, `hearth-android:35`).
- Appium sessions through `/wd/hub`, chosen by `platformName`, `appium:deviceName`,
  `appium:platformVersion` or `hearth:options.pool`.
- App upload by content hash (`POST /api/apps`, `hearth app upload`, `hearth:app:<sha256>`
  references); arbitrary app URLs are refused.
- The agent protocol: heartbeats, app downloads and artifact uploads under `/internal/agent`, with
  per-host agent tokens; the gateway reaches each device's Appium only through its agent.
- Device live view and take control (tap, swipe, text, buttons, keys, rotation); idle timeout per
  pool.

### iOS simulators (M5)

- `hearth-agent` on macOS: APFS clones of a golden simulator per template, replaced after each
  session; prebuilt WebDriverAgent support; iPads in landscape by default; `simctl` video and
  `log show` device log; WebDriverAgent MJPEG live view.
- Simulator `.app` uploads as `.zip`, unpacked with path checks.

### Security hardening

- Browser pods hold no Redis or storage credentials: each gets its own token from the operator
  and talks to the farm only through the gateway's `/internal/node` routes. A pod that served a
  session can never register again.
- Browser pods run non-root with a read-only root filesystem and the RuntimeDefault seccomp
  profile; their NetworkPolicy allows only the gateway, DNS and public addresses.
- Playwright launch options and Selenium browser options are allowlisted; WebDriver binaries are
  forced; launcher and remote-debugging flags are removed.
- Device sessions: host-reaching capabilities are dropped (`appium:options` flattened first), and
  install, file transfer and `mobile: shell`-style commands are refused.
- Agent heartbeats are accepted only for `DevicePool`s, only for the token's host, and only with
  an `agentUrl` that is http(s) and not loopback, link-local or a metadata address.
- Cookie-authenticated requests that change state or open sockets must be same-origin. The UI is
  served with a Content Security Policy and security headers; artifacts with `nosniff` and
  `Content-Disposition`.
- The bundled Redis has a password; a NetworkPolicy lets only the gateway and operator reach Redis
  and the bundled S3 store. Team keys in values must be at least 32 characters.

### Recovery and operations

- The operator replaces pods that never register (after 10 minutes; 90 s for out-of-date ones) and
  fails sessions whose browser pod or emulator pod disappears.
- The gateway fails queued sessions abandoned by a dead gateway after 30 minutes.
- Pool gauges `hearth_pool_ready`, `hearth_pool_busy` and `hearth_pool_queued`; an optional
  ServiceMonitor and Grafana dashboard; a gateway PodDisruptionBudget when replicas > 1.
- `hearth status`, `hearth app upload`, `hearth agent-token`, and `hearth up -f values.yaml`.
- End-to-end chaos tests (pod loss, Redis restart, gateway and operator restart) and a device test
  runner (`e2e/run-devices.sh`).

### Not yet included

- Server-side Playwright traces, HAR files, logs and screenshots for browser sessions.
- Signed artifact URLs, a queue position endpoint, per-team pool restrictions and device
  reservations.
- Operator metrics and OpenTelemetry traces.

### Docs and examples

- Documentation site on GitHub Pages and runnable examples for Playwright (Node, Python, Java,
  .NET), Selenium (Python, Java, Node) and Appium (Python, WebdriverIO).

[Unreleased]: https://github.com/test-zeus-ai/testzeus-hearth/compare/v0.7.0...HEAD
[0.7.0]: https://github.com/test-zeus-ai/testzeus-hearth/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/test-zeus-ai/testzeus-hearth/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/test-zeus-ai/testzeus-hearth/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/test-zeus-ai/testzeus-hearth/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/test-zeus-ai/testzeus-hearth/compare/v0.2.3...v0.3.0
[0.2.3]: https://github.com/test-zeus-ai/testzeus-hearth/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/test-zeus-ai/testzeus-hearth/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/test-zeus-ai/testzeus-hearth/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/test-zeus-ai/testzeus-hearth/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/test-zeus-ai/testzeus-hearth/releases/tag/v0.1.0
