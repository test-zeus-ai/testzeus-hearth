---
description: What anonymous usage telemetry a Hearth farm sends to TestZeus, what it never sends, and how to turn it off or send it to your own Sentry.
---

# Telemetry

A Hearth farm sends anonymous usage telemetry to TestZeus's [Sentry](https://sentry.io), so we can
see how Hearth is used and fix what breaks in real farms. It is on by default, and one setting turns
it off.

## Turn it off

=== "Helm"

    ```yaml
    telemetry:
      enabled: false
    ```

=== "hearth up"

    ```bash
    hearth up local --no-telemetry
    ```

    `hearth up` also turns it off when `HEARTH_TELEMETRY=off` or `DO_NOT_TRACK=1` is set in your
    shell. Pass the flag again on every `hearth up`, since an upgrade goes back to the chart's
    defaults.

=== "Any component"

    Set `HEARTH_TELEMETRY=off` (or `DO_NOT_TRACK=1`) in the environment of the gateway, the
    operator, a browser pod or `hearth-agent`.

With telemetry off, nothing is sent and no connection to Sentry is made. The gateway and the
operator pass the setting on: browser pods get it from the operator, and Mac and Linux agents
follow the farm's setting from their heartbeat. An agent never sends telemetry while its farm has
it off, and `HEARTH_TELEMETRY=off` on the host keeps it off even when the farm has it on.

## What is sent

| What | When | Contents |
| --- | --- | --- |
| Errors and panics | When a component logs an error or crashes | The error message, stack trace, component (`hearth-gateway`, `hearth-operator`, `hearth-node`, `hearth-agent`), Hearth version, OS and architecture, and the last few warnings before it |
| Session allocation traces | Each new session | How long the session waited for a browser or device, the engine or platform and protocol |
| Farm snapshot | A minute after the gateway starts, then hourly | For each browser pool: engine, protocol, Playwright version, `maxSessions` and ready, busy and queued counts. For each device pool: platform, device model, OS version, `maxSessions` and counts. For each host: mode, OS, architecture, CPUs, memory, agent and Xcode versions. The number of teams. Sessions started and refused since the last snapshot (by reason), and the total and longest queue wait |

Every record carries a **farm id**: a random value made once per farm and kept in its Redis. It
groups one farm's records together without saying whose farm it is.

## What is never sent

- API keys, agent and pod tokens, join codes, passwords
- Team, pool, host, device and app names
- URLs: the farm's, your apps', or the pages your tests open
- Session names, test names, client user agents and addresses
- Videos, screenshots, logs and other artifacts
- Machine host names (Sentry's `server_name` is cleared) and anything about a person

Like any HTTPS server, Sentry sees the public IP address the data comes from.

Error messages are Hearth's own and can include an internal detail such as a pod name; that is the
one place a name can appear. Turn telemetry off if that is too much.

## Send it to your own Sentry

To keep the same errors, traces and snapshots for yourself, point the farm at your own Sentry
project instead of TestZeus's:

```yaml
telemetry:
  enabled: true
  dsn: https://<key>@<your-sentry-host>/<project>
  environment: production
  tracesSampleRate: 0.2   # trace a fifth of session allocations
  snapshotSeconds: 3600
```

| Setting | Environment variable | Default |
| --- | --- | --- |
| `telemetry.enabled` | `HEARTH_TELEMETRY` (`on`/`off`) | on |
| `telemetry.dsn` | `HEARTH_SENTRY_DSN` | TestZeus's project |
| `telemetry.tracesSampleRate` | `HEARTH_TELEMETRY_TRACES_SAMPLE_RATE` | `1.0` |
| `telemetry.environment` | `HEARTH_TELEMETRY_ENVIRONMENT` | `production` |
| `telemetry.snapshotSeconds` | `HEARTH_TELEMETRY_SNAPSHOT_SECS` | `3600` |

`DO_NOT_TRACK=1` turns telemetry off wherever it is set.

## Network

Telemetry goes over HTTPS to `*.ingest.us.sentry.io` (or your own Sentry). The gateway, the
operator, browser pods and agents need outbound HTTPS for it; if your cluster blocks egress,
nothing is sent and the farm works the same.
