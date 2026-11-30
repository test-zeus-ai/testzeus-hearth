# Changelog

All notable changes to Hearth are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

The first release is being prepared. What is in the code today:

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

### Android devices (M4), gateway and operator side

- `DevicePool` custom resource; device pools from agents on hosts or, for Android, emulator pods
  run by the operator on nodes with `/dev/kvm`.
- Appium sessions through `/wd/hub`, chosen by `platformName`, `appium:deviceName`,
  `appium:platformVersion` or `hearth:options.pool`.
- App upload by content hash (`POST /api/apps`, `hearth:app:<sha256>` references); arbitrary app
  URLs are refused.
- Device-owned capabilities (`appium:udid`, ports, ...) are stripped from client requests.
- The agent protocol on the gateway: heartbeats, app downloads and artifact uploads under
  `/internal/agent`, with per-host agent tokens scoped to device id prefixes.
- Device live view and take control (tap, swipe, text, buttons, keys, rotation); idle timeout per
  pool.

### iOS simulators (M5), gateway side

- iOS device pools, `XCUITest` sessions and simulator `.app` uploads (as `.zip`) use the same
  gateway paths as Android.

### Not yet included

- `hearth-agent` (Android and iOS) and the Android emulator image.
- Server-side Playwright traces, HAR files, logs and screenshots as artifacts.
- Signed artifact URLs, a queue position endpoint, per-team pool restrictions and device
  reservations, `hearth keys create`, `hearth agent install` and an app upload command.
- Operator metrics, OpenTelemetry traces and a Grafana dashboard.

### Docs and examples

- Documentation site at hearth.dev and runnable examples for Playwright (Node, Python, Java,
  .NET), Selenium (Python, Java, Node) and Appium (Python, WebdriverIO).
