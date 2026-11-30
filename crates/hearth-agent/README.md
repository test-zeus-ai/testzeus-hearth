# hearth-agent

`hearth-agent` runs next to devices and makes them available to a Hearth farm. One binary covers
two kinds of device:

- **Android emulators**, on a Mac or Linux host (several emulators) or inside an emulator pod (one).
  Each device is one emulator plus one Appium server (UiAutomator2). Between sessions the emulator
  loads a clean Quick Boot snapshot.
- **iOS simulators**, on a Mac. Each device is an APFS clone of a *golden* simulator plus one Appium
  server (XCUITest) with its own WebDriverAgent and MJPEG ports. Between sessions the used clone is
  deleted and a fresh clone is made; simulators are never erased.

The agent dials the gateway (heartbeats, app downloads, artifact uploads). The gateway calls the
agent back at its advertised `agent_url` to prepare a device, release it and show its screen. The
agent never talks to Redis or object storage.

## Requirements

| | Android | iOS |
| --- | --- | --- |
| Host | macOS or Linux (KVM) | macOS with Xcode and simulator runtimes |
| Tools | Android SDK (`platform-tools`, `emulator`, `build-tools` for `aapt2`), an AVD | `xcrun simctl`, `plutil` |
| Appium | Appium 2 or 3 with the `uiautomator2` driver | Appium 2 or 3 with the `xcuitest` driver |
| Other | `ffmpeg` for the live view | a prebuilt WebDriverAgent (recommended) |

## Running

```sh
cargo build --release -p hearth-agent
HEARTH_AGENT_TOKEN=... ./target/release/hearth-agent --config agent.toml
```

`hearth-agent --config agent.toml cleanup [--goldens]` deletes the simulators the agent created
(every simulator whose name starts with `hearth-`), clones first and goldens only when asked.

On first start an iOS template takes a few minutes: the golden is created, booted, left to settle
and shut down. Later starts reuse it. Android saves its clean snapshot on every start, after a
warm-up session has installed the UiAutomator2 server (whose processes are then stopped), so the
snapshot always contains it. If booting from the snapshot fails, the emulator is cold-booted once
and the snapshot is saved again.

Logs go to stderr (`RUST_LOG` sets the level, `HEARTH_LOG_FORMAT=json` for JSON). Emulator and
Appium logs are written to `<work_dir>/logs/`.

## Configuration

A TOML file. Flags or environment variables override the main fields: `--gateway-url`
(`HEARTH_GATEWAY_URL`), `--host` (`HEARTH_AGENT_HOST`), `--agent-url` (`HEARTH_AGENT_URL`),
`--listen` (`HEARTH_AGENT_LISTEN`); the file itself comes from `--config` (`HEARTH_AGENT_CONFIG`).

```toml
gateway_url = "https://hearth.example.com"
# The agent token: one of agent_token, agent_token_file, or the HEARTH_AGENT_TOKEN variable.
agent_token_file = "/etc/hearth/agent-token"
# Unique per host; every device id is "<host>-<pool>-<n>".
host = "mac-01"
# How the gateway reaches this agent.
agent_url = "http://10.0.0.5:4800"
listen = "0.0.0.0:4800"          # default
work_dir = "/var/lib/hearth-agent" # default: $TMPDIR/hearth-agent
heartbeat_secs = 3               # default
app_cache_entries = 8            # uploaded apps kept on disk (LRU)

[appium]
bin = "appium"                   # default
args = []                        # extra `appium server` arguments

# Device i (all devices counted from 0, in file order) uses base + i;
# emulator console ports go up by two.
[ports]
appium = 4723
wda = 8100
mjpeg = 9100
android_system = 8200
emulator_console = 5554

[android]
sdk_root = "~/Library/Android/sdk" # default: ANDROID_HOME, ANDROID_SDK_ROOT, usual places
snapshot = "hearth-clean"          # name of the clean Quick Boot snapshot
window = false                     # show emulator windows
emulator_args = []                 # e.g. ["-gpu", "swiftshader_indirect"]
boot_timeout_secs = 300

[ios]
# DerivedData of a prebuilt WebDriverAgent; adds usePrebuiltWDA + derivedDataPath to the caps.
wda_derived_data = "/Users/ci/Library/Developer/Xcode/DerivedData/WebDriverAgent-abc"
golden_settle_secs = 30
boot_timeout_secs = 240
wda_launch_timeout_secs = 240

[[devices]]
pool = "pixel8-api35"
platform = "android"
avd = "hearth-pixel8"
count = 1

[[devices]]
pool = "iphone17-ios27"
platform = "ios"
device_type = "iPhone 17"     # name or identifier from `xcrun simctl list devicetypes`
runtime = "iOS 27.2"          # name, version or identifier from `xcrun simctl list runtimes`
count = 2

[[devices]]
pool = "ipadair11-ios27"
platform = "ios"
device_type = "iPad Air 11-inch (M4)"
runtime = "com.apple.CoreSimulator.SimRuntime.iOS-27-2"
orientation = "landscape"     # default for iPads; iPhones default to portrait
```

When two runtimes share a name, use the runtime identifier.

## Protocol

Agent → gateway, with `Authorization: Bearer <agent token>`:

- `POST /internal/agent/heartbeat` every `heartbeat_secs`, and at once after any state change:
  ```json
  {"host": "mac-01", "agentUrl": "http://10.0.0.5:4800", "agentToken": "<random>",
   "devices": [{"id": "mac-01-iphone17-ios27-1", "pool": "iphone17-ios27", "platform": "ios",
     "deviceName": "iPhone 17", "osVersion": "27.2", "state": "ready",
     "appiumUrl": "http://127.0.0.1:4724", "caps": {"appium:udid": "…"}, "session": null}]}
  ```
  The gateway never calls `appiumUrl`: Appium only listens on localhost, and every W3C command
reaches it through the agent's `/devices/{id}/appium/...` route. `agentToken` is made at start (32 random bytes, hex) and changes when the agent restarts.
- `GET /internal/agent/apps/{sha256}`: an uploaded app, streamed to disk and checked against the
  hash before use.
- `PUT /internal/agent/sessions/{session}/artifacts/{name}`: raw body, streamed, with
  `Content-Length`. Names: `video.mp4`, `device.log`.

Gateway → agent, with `Authorization: Bearer <agentToken>` (anything else gets `401`):

| Call | Body | Answer |
| --- | --- | --- |
| `POST /devices/{id}/prepare` | `{"session": "…", "app": {"sha256": "…", "name": "app.apk"} \| null}` | `200 {"caps": {…}}`; `409` not ready; `404` unknown device; `400` bad session id; `500` install/recording failed (the device then resets) |
| `POST /devices/{id}/release` | `{"session": "…"}` | `202`; repeated release of the same session is also `202`; `409` other session |
| `GET /devices/{id}/stream` | | `multipart/x-mixed-replace; boundary=hearthframe` JPEG parts; `?frame=1` returns one JPEG |
| `ANY /devices/{id}/appium/session...` | W3C command | Forwarded to the device's Appium on localhost while the device has a session; nothing outside `/session` is reachable |
| `GET /healthz` | | `200 ok` (no token) |

Session ids must match `[A-Za-z0-9_-]{1,128}`.

### Device states

`booting → ready → busy → resetting → ready`. A reset is tried twice; after the second failure the
device is `failed`. Failed devices are rebooted every two minutes and come back as `ready` when that
works. `session` is set while `busy` and `null` otherwise (it is cleared when the release starts).

### Capabilities

The heartbeat `caps` are device-owned and must override what a client sends:

- Android: `platformName`, `appium:automationName` (`UiAutomator2`), `appium:udid`
  (`emulator-<port>`), `appium:deviceName`, `appium:platformVersion`, `appium:systemPort`.
- iOS: `platformName`, `appium:automationName` (`XCUITest`), `appium:udid`, `appium:deviceName`,
  `appium:platformVersion`, `appium:wdaLocalPort`, `appium:mjpegServerPort`,
  `appium:isHeadless` (`true`), `appium:settings` (`{"mjpegFixOrientation": true}`) and, with a prebuilt WDA,
  `appium:usePrebuiltWDA` and `appium:derivedDataPath`.

The `prepare` answer contains the device caps again (the iOS udid changes with every reset, so the
`prepare` answer is the freshest copy) plus app caps: `appium:appPackage` and
`appium:appActivity` for an APK, `appium:bundleId` for an iOS app.

### Apps

- Android: an `.apk`, installed with `adb install -r -g`; package and launchable activity come
  from `aapt2 dump badging`.
- iOS: a `.zip` holding one simulator `.app` (at the top or under `Payload/`). The zip is unpacked
  with path checks (no absolute paths, no `..`, no symlinks leading outside, size and entry
  limits), installed with `simctl install`, and the bundle id is read from `Info.plist`.

### Recording and live view

- Android: `screenrecord --time-limit 0` on the device during the session, pulled as `video.mp4`
  on release; `logcat -d` as `device.log`. Live view: `screenrecord --output-format=h264` piped
  through `ffmpeg` to MJPEG (frames arrive when the screen changes).
- iOS: `simctl io recordVideo --codec=h264` as `video.mp4`; `log show` for the session's time span
  as `device.log`. Live view: WebDriverAgent's MJPEG server, parsed by `Content-Length` (its
  multipart boundary is malformed) and re-served with a proper boundary.

## Known limits

- Several Android devices from one AVD run with `-read-only`; they share the snapshot that exists,
  so run that AVD once with `count = 1` first to create it.
- The iOS live view works while WebDriverAgent runs, which is from the warm-up on. If WDA is
  restarted by a client session, the stream reconnects only when the viewer reconnects.
- The app cache downloads one app at a time.
- Reserved pools that keep a team's apps between sessions are not implemented yet.
- Simulators named `hearth-*` belong to the agent; `cleanup` deletes them.
