# Mobile devices (Appium)

Appium clients use the same `/wd/hub` as Selenium. When the capabilities say `platformName:
Android` or `iOS`, the gateway picks a device instead of a browser, gets it ready, and opens an
Appium session on it for you.

!!! warning "Status"
    The gateway side of device sessions is built and tested with unit tests. The device agent
    (`hearth-agent`) that runs next to emulators and simulators is still being finished, and the
    Android emulator image is not published yet. Until both land, device pools have no devices.

## Where devices come from

A **device pool** is a set of identical devices, for example "Pixel 8, Android 15" or "iPad Air,
iOS 27.2". Devices join a pool in one of two ways:

- **Agents on hosts.** A machine outside the cluster runs `hearth-agent` next to its devices: a Mac
  with iOS simulators, or a Linux or macOS machine with Android emulators. The agent reports its
  devices to the gateway every few seconds. See [Device agents on hosts](agents.md).
- **Emulator pods** (Android only). With `cluster:` set on a `DevicePool`, the operator runs
  Android emulators as pods, each with its own Appium and agent. The nodes need `/dev/kvm`.

Unlike browser pods, devices are reused: after a session the agent resets the device and reports it
ready again.

## Declare a pool

In the chart values:

```yaml
devicePools:
  - name: pixel8
    platform: android
    deviceName: Pixel 8
    osVersion: "15"
    cluster: { warm: 1 }          # omit to use agents on hosts
  - name: ipad-air
    platform: ios
    deviceName: iPad Air 11-inch (M3)
    osVersion: "27.2"
```

Each entry becomes a `DevicePool` resource:

| Field | Default | Meaning |
| --- | --- | --- |
| `platform` | (required) | `android` or `ios` |
| `deviceName` | `""` | Shown to users; matched against `appium:deviceName` |
| `osVersion` | `""` | Matched against `appium:platformVersion` |
| `maxSessions` | `10` | Most sessions at once; for emulator pods, also the most pods |
| `queueTimeoutSeconds` | `300` | How long a request may wait for a free device |
| `idleTimeoutSeconds` | `300` | A session with no command for this long is ended |
| `cluster` | unset | Android only: run emulators as pods (below) |

A pool that an agent reports but that has no `DevicePool` still works, with the default timeouts.
The `DevicePool` adds limits and shows up in `kubectl get devicepools`.

### Emulators in the cluster

```yaml
cluster:
  warm: 1                       # idle emulators kept booted
  image: ""                     # defaults to the chart's android.image
  resources: { cpu: "4", memory: 6Gi, shm: 512Mi }
  nodeSelector: { hearth.dev/kvm: "true" }
  scaleDownDelaySeconds: 300    # idle emulators above warm go after this long
```

What you need to know:

- The emulator needs hardware virtualisation. Nodes must expose `/dev/kvm`; on most clouds that
  means bare-metal or nested-virtualisation instance types. Use `nodeSelector` to land the pods on
  them.
- Emulator pods run **privileged** to use `/dev/kvm`. Put them on dedicated nodes.
- Each pod runs an emulator, Appium (port 4723) and `hearth-agent` (port 4724). The agent reports
  the device as `cluster-<pod name>` using the chart's `cluster` agent token.
- The operator sizes emulator pools like browser pools: `warm` idle emulators plus one per queued
  request, up to `maxSessions`. See [Pools and scaling](pools-and-scaling.md).

## Upload your app

Devices never download apps from a URL you pass. You upload the app once, and refer to it by its
SHA-256:

```bash
curl -sS -X POST "$HEARTH_URL/api/apps" \
  -H "Authorization: Bearer $HEARTH_KEY" \
  -H "x-filename: app-debug.apk" \
  --data-binary @app-debug.apk
```

```json
{"sha256": "9f2c...", "name": "app-debug.apk", "size": 5242880, "uploadedMs": 1796000000000, "ref": "hearth:app:9f2c..."}
```

- Android: an `.apk`. iOS simulators: the simulator `.app` folder packed as a `.zip` (or
  `.app.zip`). `.ipa` files are refused; simulators cannot run device builds.
- Up to 2 GiB. The same bytes always get the same reference, so uploading again is harmless.
- Apps belong to your team. `GET /api/apps` lists them; the web UI has an **Apps** page that does
  the same upload and copies the reference.

!!! note
    An error message from the gateway mentions `hearth app upload`. That CLI command is not
    built yet; use the API or the web UI.

## Connect

Put the reference in `appium:app`:

=== "Python"

    ```python
    from appium import webdriver
    from appium.options.common import AppiumOptions
    from appium.webdriver.client_config import AppiumClientConfig

    hub = "https://hearth.example.com/wd/hub"
    options = AppiumOptions()
    options.set_capability("platformName", "Android")
    options.set_capability("appium:automationName", "UiAutomator2")
    options.set_capability("appium:app", "hearth:app:9f2c...")
    options.set_capability("hearth:options", {"pool": "pixel8"})

    config = AppiumClientConfig(remote_server_addr=hub, username="hearth", password=key)
    driver = webdriver.Remote(hub, options=options, client_config=config)
    ```

=== "WebdriverIO"

    ```js
    import { remote } from "webdriverio";

    const driver = await remote({
      protocol: "https",
      hostname: "hearth.example.com",
      port: 443,
      path: "/wd/hub",
      headers: { Authorization: `Bearer ${process.env.HEARTH_KEY}` },
      capabilities: {
        platformName: "iOS",
        "appium:automationName": "XCUITest",
        "appium:app": "hearth:app:4b1e...",
        "appium:deviceName": "iPad",
      },
    });
    ```

Runnable: [`examples/appium-python`](https://github.com/hearth-dev/hearth/tree/main/examples/appium-python)
and [`examples/appium-node`](https://github.com/hearth-dev/hearth/tree/main/examples/appium-node).

### How the device is picked

1. `hearth:options.pool`, if set, picks a pool by name (it must be of the right platform).
2. Otherwise, pools of that `platformName` are filtered by `appium:deviceName` (a case-insensitive
   substring of the pool's `deviceName`, so `"iPad"` matches `"iPad Air 11-inch (M3)"`) and by
   `appium:platformVersion` (equal to the pool's `osVersion`, or a prefix of it: `"27"` matches
   `"27.2"`).
3. Of the matches, the pool with the highest `osVersion` wins.

If nothing matches, the session is refused with `this farm has no ios "iPhone" 26 devices` (or
similar).

### Capabilities the farm owns

These point at resources on the device's host, so a client may not set them. The gateway removes
them (top level and inside `appium:options`) and puts in the device's own values:

`appium:udid`, `appium:webDriverAgentUrl`, `appium:wdaLocalPort`, `appium:mjpegServerPort`,
`appium:systemPort`, `appium:derivedDataPath`, `appium:chromedriverPort`, `appium:avd`

The gateway also removes `hearth:options`, `se:*` capabilities and the `hearth:app:` reference.
The agent installs the app and adds what Appium needs to launch it (for example
`appium:appPackage` or `appium:bundleId`). Every other capability you send reaches Appium as is.

## During and after a session

- Commands go through the gateway to the device's Appium; the session id you see is the farm's.
- `driver.quit()` (W3C `DELETE /session/{id}`) ends the session. The gateway tells the agent to
  release the device; the agent stops recording, uploads the artifacts and resets the device.
- A session with no command for `idleTimeoutSeconds` (5 minutes by default) is ended and marked
  failed: `ended after no command for too long`.
- If the agent restarts mid-session and reports the device free, the session is marked failed:
  `the device restarted during the session`.
- The web UI shows the device screen live, and **take control** sends taps, swipes, text,
  hardware buttons, keys and rotation through the running Appium session. See
  [The web UI](ui.md).

## Not built yet

- Reserving devices for a team (`Team.spec.reserved`) and keeping a team's apps installed between
  sessions.
- A CLI command to upload apps.
- Real iOS hardware. Hearth targets simulators on Mac hosts.
