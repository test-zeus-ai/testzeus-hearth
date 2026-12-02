# Roadmap

Where Hearth is and where it is going. The design record is [docs/DESIGN.md](docs/DESIGN.md);
what ships is in the [changelog](CHANGELOG.md). Dates are not promised. To propose or pick up an
item, open or comment on an issue first.

## Done (in the code today)

| Milestone | What |
| --- | --- |
| M1: Playwright browsers on Kubernetes | Gateway, operator, browser pods, Playwright and CDP, fair queue, team limits, warm pools, video to S3, Helm chart, `hearth up` on kind |
| M2: Selenium | W3C `/wd/hub` for Chromium and Firefox, idle timeouts, Grid-style status |
| M3: Live view and web UI | MJPEG live view, take control, sessions, recordings, pools, team keys |
| M4: Android | `hearth-agent` on hosts and in emulator pods, `DevicePool`, Appium through `/wd/hub`, app upload by hash, snapshot reset |
| M5: iOS | Simulators on Macs, prebuilt WebDriverAgent, golden clone reset, rotation, iPad landscape |
| M6: Hardening | Prometheus metrics and a Grafana dashboard, chaos tests, security review, CI, multi-arch images, chart release |
| M7: Docs and examples | docs site, guides per protocol and platform, examples in several languages, the scenario test matrix |
| v0.1.0: first release | Images, chart, `hearth` and `hearth-agent` archives with `SHA256SUMS`, the one-line installer; `hearth up local`, `hearth up aws`, `hearth up gcp`, `hearth down`; `hearth doctor`, `sessions`, `stop`, `open`, `connect`; `hearth mcp`, `hearth skills install` and the Claude Code plugin marketplace |
| v0.2.0: telemetry | Usage telemetry to Sentry (errors, session traces, an hourly farm snapshot, tagged with the farm's host, location and optional organization) with `telemetry.enabled`, `--no-telemetry`, `HEARTH_TELEMETRY=off` and `DO_NOT_TRACK` to turn it off, and `telemetry.dsn` for your own Sentry |

## Next

Planned features, from the "not built yet" notes in the guides:

**Sessions and artifacts**

- Server-side Playwright traces, HAR files with credential masking, console and driver logs, and
  screenshots ([Artifacts](docs/guide/artifacts.md)).
- Signed, short-lived artifact URLs instead of streaming through the gateway.
- Farm-side session options in the URL or a `hearth-options` header
  ([Playwright](docs/guide/playwright.md)).

**Queue and scaling**

- Per-team fairness inside a pool's queue.
- `GET /api/queue` with queue position and ETA.
- Growing the warm pool from recent bursts ([Pools and scaling](docs/guide/pools-and-scaling.md)).

**Teams and devices**

- Restricting a team to some pools (`Team.spec.pools`).
- Reserved devices for a team (`Team.spec.reserved`), keeping a team's apps installed between
  sessions.
- `hearth keys create` to make keys from the CLI ([Teams and keys](docs/guide/teams-and-keys.md)).

**Operations**

- Operator metrics and OpenTelemetry traces ([Operations](docs/guide/operations.md)).
- Log level and format exposed as chart values.

## Later and under discussion

- Real iOS hardware (Hearth targets simulators today).
- Testing and documenting Playwright's `exposeNetwork` through the gateway.
- Several agent downloads of apps at once (the agent's app cache fetches one at a time).
- The 1.0 feature set in [docs/DESIGN.md](docs/DESIGN.md#2-feature-set): extensions, client
  certificates and network profiles as session options.

## Known limits

- Playwright clients must match a pool's `major.minor`; the default chart runs 1.65.
- Android emulator pods need nodes with `/dev/kvm` and run privileged.
- A Mac host is single-tenant: simulators share one user account.
- Several Android devices from one AVD share one snapshot; run that AVD once with `count = 1`
  first.
- The iOS live view reconnects only when the viewer reconnects if a session restarts
  WebDriverAgent.
