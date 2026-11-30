# Device agents on hosts

iOS simulators only run on macOS, and Android emulators need hardware virtualisation that many
clusters do not have. So devices can live on machines outside the cluster. Each such machine runs
`hearth-agent`, which reports its devices to the gateway and gets them ready for sessions.

!!! warning "Status"
    `hearth-agent` is being finished and is not in the repository yet. This page describes the
    agent protocol as the gateway implements it today, and the setup on the cluster side. Agent
    flags and configuration are marked as TODO until the agent lands.

## What the agent does

- Keeps its devices booted, each with its own Appium server.
- Reports them to the gateway every 3 seconds with a heartbeat.
- When the gateway hands it a session: installs the app (downloaded from the gateway), starts
  recording, and returns the capabilities Appium needs to launch the app.
- When the session ends: stops recording, uploads the artifacts to the gateway, resets the device
  and reports it ready again.
- Serves an MJPEG live view of each device's screen.

The agent never touches Redis or object storage. The gateway holds the only credentials for both.

## 1. Give the host a token

List the host in the chart values. Each host gets its own token:

```yaml
agents:
  - host: mac-1
  - host: mac-2
```

```bash
helm upgrade hearth oci://ghcr.io/hearth-dev/charts/hearth -n hearth -f values.yaml
kubectl -n hearth get secret hearth-agent-mac-1 -o jsonpath='{.data.token}' | base64 -d
```

- The token lives in the Secret `<release>-agent-<host>` (key `token`), labelled
  `hearth.dev/agent: <host>`. It is generated once and kept across upgrades and uninstalls.
- The operator publishes the SHA-256 of every agent token within a few seconds. Only the hash is
  stored in Redis.
- A token speaks for one host. Every device id that agent reports must start with `<host>-`, for
  example `mac-1-ipad-air-1`. A heartbeat with another host name, or a device id with another
  prefix, is refused with `403`.
- To rotate a token, delete the Secret and run `helm upgrade` again (a new one is generated), or
  write a new value into the Secret yourself. Restart the agent with the new token.

You can also create the Secret without the chart:

```bash
kubectl -n hearth create secret generic hearth-agent-mac-3 --from-literal=token="$(openssl rand -hex 24)"
kubectl -n hearth label secret hearth-agent-mac-3 hearth.dev/agent=mac-3
```

Copy the token to the host through your usual secret channel; do not paste it in chat or commit it.

## 2. Install and run the agent

The release archives (`hearth-<platform>.tar.gz` on the
[releases page](https://github.com/hearth-dev/hearth/releases)) contain `hearth-agent` next to
`hearth`.

<!-- TODO(agent): install steps: binary location, `hearth agent install` (launchd on macOS, systemd on Linux?), and how the token is passed (flag, env var, file). -->
<!-- TODO(agent): configuration: the full list of flags / env vars / config file keys, e.g. gateway URL, host name, the URL the gateway should use to reach the agent (agentUrl), listen address and port, device templates per pool. -->
<!-- TODO(agent): Xcode / Android SDK prerequisites and versions; prebuilt WebDriverAgent bundle; Appium version and drivers (XCUITest, UiAutomator2). -->

For reference, the in-cluster emulator pods the operator creates start the agent with these
environment variables, which shows what the agent needs to know:

| Variable | Value in emulator pods |
| --- | --- |
| `HEARTH_GATEWAY_URL` | `http://<release>-gateway:<port>` |
| `HEARTH_AGENT_TOKEN` | the `cluster` agent token |
| `HEARTH_HOST` | `cluster` |
| `HEARTH_POOL` | the `DevicePool` name |
| `HEARTH_DEVICE_NAME`, `HEARTH_OS_VERSION` | from the `DevicePool` |
| `HEARTH_POD_NAME`, `HEARTH_POD_IP` | the pod's name and IP |

The agent in those pods listens on port 4724 and answers `GET /healthz`; Appium listens on 4723.

<!-- TODO(agent): confirm these variable names apply to agents on hosts too, and which extra ones hosts need. -->

## 3. Networking

Traffic goes both ways, so plan for both directions:

| From | To | What |
| --- | --- | --- |
| Agent | Gateway URL, path `/internal/agent/...` | Heartbeats, app downloads, artifact uploads (bearer agent token) |
| Gateway pods | The agent's `agentUrl` | Prepare and release a device, live view stream (bearer token the agent chose) |
| Gateway pods | Each device's `appiumUrl` | Every Appium command of a session |

- **The agent dials the gateway.** It needs only outbound access to the farm's URL, the same one
  your tests use. On macOS this also avoids Local Network restrictions on LaunchAgents, which block
  inbound-initiated discovery but not outbound connections.
- **The gateway must reach the agent and Appium.** The addresses come from the heartbeat
  (`agentUrl`, `appiumUrl`), so they must be addresses that gateway pods can route to: a private
  network shared with the cluster, a VPN, or a tunnel. `localhost` will not work.
- The gateway calls Appium without credentials. Allow the Appium and agent ports only from your
  cluster's egress addresses.

<!-- TODO(agent): whether the agent can serve TLS on agentUrl / appiumUrl, or should sit behind a tunnel; recommended firewall rules. -->

## Check that devices joined

```bash
kubectl -n hearth get devicepools
```

The `READY` column counts devices their agents reported free, `BUSY` those in a session. The web
UI's **Pools** page and `GET /api/pools` show the same counts. A device whose last heartbeat is
more than 15 seconds old is never handed out, even if it is still counted as ready.

## Running a Mac host well

What running simulators at scale teaches (the agent is built around these):

- One Appium per simulator; WebDriverAgent is prebuilt and started once, then kept across
  sessions.
- Reset by cloning a golden simulator (seconds), never by erasing it (minutes). All warm-up happens
  during reset, never on the session path.
- iPad templates boot in landscape. Rotation waits until the window has turned.
- **Treat a Mac host as single-tenant.** Simulators share the Mac's user account, keychain and
  file system. Do not mix teams with different trust levels on one Mac, and do not use it for
  anything else.

<!-- TODO(agent): golden simulator management, retirement grace period, and per-host capacity settings. -->

## The protocol

For agent authors and for debugging. The agent authenticates with `Authorization: Bearer <agent
token>`.

### `POST /internal/agent/heartbeat`

Every 3 seconds:

```json
{
  "host": "mac-1",
  "agentUrl": "http://10.0.4.21:4724",
  "agentToken": "<a token the gateway must send back to the agent>",
  "devices": [
    {
      "id": "mac-1-ipad-air-1",
      "pool": "ipad-air",
      "platform": "ios",
      "deviceName": "iPad Air 11-inch (M3)",
      "osVersion": "27.2",
      "state": "ready",
      "appiumUrl": "http://10.0.4.21:4730",
      "caps": { "appium:udid": "6F1C...", "appium:wdaLocalPort": 8101 },
      "session": null
    }
  ]
}
```

- `state` is `booting`, `ready`, `busy`, `resetting` or `failed`. While the gateway holds a device
  for a session, the agent's `state` does not take it away; if the agent reports `ready` with no
  `session` during a session (it restarted), the session is marked failed.
- `caps` are device-owned Appium capabilities; they override what a client sends.
- Answers `{"ok": true}`, or `401 bad_token`, `403 wrong_host`, `403 wrong_device`.

### `GET /internal/agent/apps/{sha256}`

Downloads an uploaded app as `application/octet-stream`.

### `PUT /internal/agent/sessions/{session}/artifacts/{name}`

Uploads one artifact (raw body). `name` is letters, digits, `.`, `-` and `_`. The session must be
on a device of this host. Answers `201`.

### Gateway to agent

With `Authorization: Bearer <agentToken from the heartbeat>`:

- `POST {agentUrl}/devices/{id}/prepare` with `{"session": "...", "app": {"sha256", "name"} | null}`
  answers `{"caps": {...}}`: install the app, start recording, return capabilities such as
  `appium:appPackage` or `appium:bundleId`.
- `POST {agentUrl}/devices/{id}/release` with `{"session": "..."}`: stop recording, upload, reset.
- `GET {agentUrl}/devices/{id}/stream` (and `?frame=1` for one JPEG): MJPEG live view.
