# Hearth — design

> Status: approved 2026-11-30. M1 in progress.

Hearth is an open-source browser and device farm for Kubernetes. A team installs one Helm chart.
From then on, Playwright, Selenium and Appium runners point at a single URL. Hearth starts browsers
and devices on demand, queues requests when the farm is full, scales the cluster up and down, and
keeps a video, trace and logs for every session.

The mascot is **Ember**, a small fire spirit living on a pile of logs. The hearth is the farm; every
log is a browser or a device, and Ember keeps them burning.

## 1. Goals

1. **One line to install.** `helm install hearth oci://ghcr.io/<org>/charts/hearth` on any
   conformant cluster gives a working farm, with Redis and MinIO bundled. `hearth up` does the same
   on a local kind cluster.
2. **No client plugins.** Runners use their framework's own remote API:
   - Playwright: `chromium.connect(wsEndpoint)` (any client language), plus `connectOverCDP`.
   - Selenium: a Grid-compatible `/wd/hub`.
   - Appium: a W3C `/wd/hub` that picks an Android emulator or iOS simulator from capabilities.
3. **Scales itself.** Idle farm costs almost nothing; a burst of 500 sessions queues, scales the
   pools and drains.
4. **Every session is observable.** Live view while it runs; video, Playwright trace, HAR, logs and
   screenshots stored in S3-compatible storage when it ends.
5. **Teams are isolated.** API keys map to teams; each team has its own concurrency limits, pools and
   artifacts.

Not goals for 1.0: real iOS hardware (simulators and Mac hosts only), test orchestration or
reporting dashboards, codegen, AI features.

1.0 ships a **small web UI** (mandatory): sessions list with filters, live view and take control,
video and trace playback, queue and pool status, team keys. Docs live at **hearth.dev**, served by
GitHub Pages. License: **Apache-2.0**.

## 2. Feature set (parity with what we run internally)

| Area | 1.0 |
| --- | --- |
| Engines | Chromium (Chrome for Testing), Firefox, WebKit; several Playwright versions side by side |
| Protocols | Playwright WS, CDP (Chromium), Selenium W3C (Chromium, Firefox), Appium W3C |
| Devices | Android emulators (KVM nodes), iOS simulators on Mac hosts that join the farm |
| Session options | viewport, device descriptor, locale, timezone, geolocation, proxy, permissions, extensions (Chromium), HTTP credentials, client certificates, offline/network profile |
| Live view | browser-side live view and input ("take control"), device MJPEG with tap/swipe/type/rotate |
| Artifacts | video (WebM/MP4), Playwright trace, HAR (masked), console/driver logs, screenshots, downloads |
| Lifecycle | fair queue with position and ETA, per-team limits, idle and max-duration timeouts, keepalive |
| Devices extra | app upload (APK, simulator .app zip) by hash, reset to clean snapshot between sessions, goldens (iOS clones), reserved device pools per team, iPad landscape default |
| Ops | Prometheus metrics, OpenTelemetry traces, health endpoints, KEDA-free autoscaling (operator), graceful drain |
| Security | API keys, per-team isolation, signed artifact URLs, NetworkPolicies, no private-network egress from sessions by default |

## 3. Architecture

```
            Playwright / Selenium / Appium runners
                          │  one URL, API key
                          ▼
                 ┌──────────────────┐        ┌───────────┐
                 │  hearth-gateway  │◀──────▶│  Redis    │ sessions, queue,
                 │  (stateless, N)  │        │ (Valkey)  │ leases, limits
                 └──┬─────┬──────┬──┘        └───────────┘
       WS/HTTP proxy│     │      │ W3C proxy        ▲
                    ▼     │      ▼                  │ heartbeats
        ┌──────────────┐  │  ┌──────────────┐   ┌───┴────────────┐
        │ browser pods │  │  │ android pods │   │ Mac hosts       │
        │ (one session │  │  │ emulator +   │   │ hearth-agent +  │
        │  each)       │  │  │ appium+agent │   │ sims + appium   │
        └──────────────┘  │  └──────────────┘   └────────────────┘
                          ▼
                 ┌──────────────────┐        ┌───────────────┐
                 │ hearth-operator  │        │ S3 / MinIO     │ artifacts, apps
                 │ (pools, scaling) │        └───────────────┘
                 └──────────────────┘
```

Four binaries, one Rust workspace:

- **hearth-gateway** — the only public endpoint. Auth, queue, allocation, protocol proxies, live
  view, artifact URLs, metrics. Stateless; all shared state in Redis so any replica serves any
  session.
- **hearth-operator** — watches `BrowserPool`, `DevicePool`, `Team` custom resources and keeps the
  right number of warm pods per pool from the demand the gateway publishes. Replaces KEDA.
- **hearth-node** — runs inside every browser and Android pod: launches the browser or emulator,
  serves Playwright/WebDriver/Appium on localhost, records video, uploads artifacts, reports health.
- **hearth-agent** — the same role for Mac hosts: manages a set of iOS simulators, WDA, goldens,
  and heartbeats to the gateway. Installed with `hearth agent install` (launchd).

Plus **hearth** (CLI): `up`, `down`, `status`, `keys`, `agent install`, `upload-app`.

### 3.1 Why one session per browser pod

Internally we pack 2–3 browser contexts into a long-lived Playwright server pod. That gives
density, but it forced shared-context rules on clients (`contexts()[0]`, no `newContext`), let one
tenant's crash hit another's session, and needed a per-pod slot counter, breaker and reconcile loop.

Hearth gives every session its own pod, taken from a **warm pool** of pods that are already booted
and waiting:

- A client gets a whole browser: `newContext`, `close`, extensions and CDP all just work.
- Isolation is the pod boundary; a NetworkPolicy and resource limits apply per session.
- Video for every engine comes from one place (Xvfb + ffmpeg), not CDP screencast for Chromium and
  something else for the rest.
- Allocation is "claim a ready pod", a single Redis compare-and-set; no slot counting.
- A finished pod is deleted, never reused, so nothing leaks between sessions.

The cost is cold start when the warm pool runs dry (2–4 s for a browser pod on a warm node, much
longer if the cluster must add a node) and lower density. Warm pool size per pool is configurable,
and the operator grows it from recent demand.

### 3.2 Session flow (Playwright)

1. Runner connects to `wss://hearth.example.com/playwright/chromium?token=…&timezone=Europe/Paris`.
   Options can also come as a JSON `hearth-options` header.
2. Gateway authenticates the key → team, checks the team's limit, and picks the pool from engine +
   client Playwright version (`User-Agent: Playwright/1.64.1`). A version with no pool is refused
   with a clear message before the WS upgrade.
3. Gateway claims a ready pod (Lua CAS on `pool:<id>:ready`). If none, it enqueues and holds the
   upgrade, sending nothing until a pod is ready or the queue timeout passes (then HTTP 429 with
   `Retry-After`). Queue position and ETA are visible at `GET /api/queue`.
4. Gateway tells the pod's hearth-node to start the session with the options, gets back the local
   Playwright server URL, and splices the client WS to it.
5. When the client disconnects (or idle/max timeout hits), hearth-node stops video, uploads
   artifacts, and the pod exits. The operator deletes it and a fresh warm pod replaces it.

Selenium and Appium follow the same claim/queue/splice steps over W3C HTTP; the session id the
client sees is a Hearth id that maps to the pod or device.

### 3.3 Devices

Android pods are a pool like browsers, but expensive (4 CPU, 4–6 GiB, KVM node) and slow to boot,
so the default warm pool is 1 and pods are **reused**: after a session, hearth-node reloads the
clean Quick Boot snapshot (~10 s) instead of deleting the pod.

iOS simulators live on Mac hosts outside the cluster. Each Mac runs hearth-agent, which registers
its simulators with the gateway by heartbeat. Lessons carried over from our farm:

- One Appium per simulator; WDA started once with a prebuilt bundle and kept across sessions.
- Reset by APFS-cloning a golden simulator (~7 s), never by erase (minutes). Goldens are retired
  with a grace period, never deleted while clones exist.
- All WDA warm-up happens during reset, never on the session path.
- Live view uses WDA's MJPEG stream with `mjpegFixOrientation`; parse parts by Content-Length.
- Rotation: wait for the window to actually turn; report apps that keep their orientation.
- iPad templates boot in landscape.
- Neighbouring simulators are deprioritised while one is leased.
- LaunchAgent Local Network restrictions: the agent dials the gateway, never the reverse.

Device templates (model, OS version, image) are a `DevicePool` resource. Apps are uploaded once
(`hearth upload-app app.apk` → `hearth:sha256:…`) and referenced in capabilities; the device fetches
them from object storage with a short-lived signed URL.

Reserved pools: a `Team` can reserve N devices of a template; they leave the shared pool and keep
the team's installed apps between sessions.

### 3.4 State in Redis

All keys under a configurable prefix. Every state change is a Lua script so gateway replicas never
race (the allocation race was a real incident internally).

- `session:<id>` — team, pool, pod/device, protocol, timestamps, upstream address.
- `pool:<id>:ready` (set), `pool:<id>:queue` (sorted set by enqueue time, per-team fairness).
- `team:<id>:active` — counter for limits, reserved atomically on claim.
- `device:<id>` — state machine `booting → ready → leased → resetting → ready | failed | lost`.
- `demand:<pool>` — what the operator reads to size warm pools.

### 3.5 Custom resources

```yaml
apiVersion: hearth.dev/v1alpha1
kind: BrowserPool
metadata: { name: chromium-1-64 }
spec:
  engine: chromium            # chromium | firefox | webkit
  playwrightVersion: "1.64"
  protocols: [playwright, cdp, webdriver]
  warm: { min: 2, max: 20 }   # idle ready pods kept
  maxSessions: 200            # hard cap for the pool
  resources: { cpu: "1", memory: 2Gi, shm: 1Gi }
---
apiVersion: hearth.dev/v1alpha1
kind: DevicePool
metadata: { name: pixel8-api35 }
spec:
  platform: android           # android | ios
  device: Pixel 8
  osVersion: "15"
  image: ghcr.io/<org>/hearth-android:api35
  warm: { min: 1, max: 10 }
  # ios pools have no image; capacity comes from Mac hosts registering this template
---
apiVersion: hearth.dev/v1alpha1
kind: Team
metadata: { name: checkout }
spec:
  maxSessions: 50
  pools: [chromium-1-64, pixel8-api35]   # empty = all
  reserved: [{ pool: pixel8-api35, count: 2 }]
```

API keys are Secrets labelled `hearth.dev/team: checkout`; `hearth keys create checkout` makes one.

### 3.6 Autoscaling

The operator reconciles every few seconds:
`wanted = clamp(active + queued + warm.min + recentBurst, warm.min, maxSessions)`.
It creates pods to reach `wanted` and lets idle ready pods above it expire after a cool-down
(default 10 min). Node scaling is left to the cluster autoscaler or Karpenter: pending pods trigger
new nodes; Hearth marks busy pods `safe-to-evict: false` so nodes with live sessions are not
drained.

### 3.7 Artifacts

hearth-node writes to local disk during the session and streams uploads to object storage when it
ends: `<team>/<date>/<session>/{video.webm,trace.zip,network.har,logs/…,screenshots/…}`. HAR and
traces are masked for credential headers and fields. The gateway serves `GET /api/sessions/<id>`
with signed, short-lived URLs, and a minimal built-in session page (live view, video, trace
viewer).

### 3.8 Security

- Keys are random 256-bit tokens, stored only as SHA-256 hashes; a key only sees its team's sessions and artifacts (foreign ids
  answer 404).
- Session pods: non-root where the engine allows, read-only root FS, NetworkPolicy blocks cluster
  and private ranges by default (configurable allow-list), no service account token.
- Pods reach the gateway; the gateway reaches pods with a per-pod secret, never a shared key.
- Device capabilities that point at host resources (`udid`, `webDriverAgentUrl`, ports) are
  stripped from client requests; apps only by uploaded hash, never arbitrary URLs.
- Mac hosts: one agent token per host, scoped to the device ids it may register.

## 4. Technology

- Rust 2024, tokio, axum/hyper (HTTP + WS proxy), tokio-tungstenite, `kube` + `k8s-openapi` for the
  operator, `fred` or `redis` crate with Lua scripts, `object_store` for S3/GCS/Azure/MinIO,
  `prometheus-client`, `tracing` + OpenTelemetry.
- Browser images: built on `mcr.microsoft.com/playwright:<ver>` + Xvfb + ffmpeg + hearth-node;
  one image per Playwright version; chromedriver and geckodriver for Selenium.
- Android image: Ubuntu + SDK cmdline-tools + one system image per API + Appium 3 + UiAutomator2 +
  hearth-node.
- Chart: one umbrella chart, optional bundled Valkey and MinIO, CRDs, default pools for Chromium,
  Firefox and WebKit on the latest Playwright version.

## 5. Milestones

1. **M1 — Browsers on k8s.** Gateway, operator, hearth-node, Playwright connect + CDP, queue, team
   limits, warm pools, video + trace to MinIO, Helm chart, `hearth up` on kind, e2e tests with
   Playwright clients in Node and Python.
2. **M2 — Selenium + live view.** W3C proxy for Chromium/Firefox, live view and take-control page,
   HAR masking, session page.
3. **M3 — Android.** Android image, DevicePool, Appium W3C endpoint, app upload, snapshot reset,
   device live view and input.
4. **M4 — iOS.** hearth-agent for macOS, simulator templates, goldens, MJPEG, rotation, reserved
   pools.
5. **M5 — Hardening.** OIDC option, quotas and dashboards, chaos tests, docs site, public release.

## 6. Decisions

- Name Hearth, CRD group `hearth.dev`, docs site at hearth.dev on GitHub Pages.
- License Apache-2.0.
- A small web UI ships in 1.0 (see Goals).
