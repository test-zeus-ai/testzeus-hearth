---
name: hearth-devices
description: Add Android emulators and iOS simulators to a TestZeus Hearth farm and run Appium tests on them - add a Mac with `hearth hosts add` and one pasted join line, choose its simulators with `hearth hosts plan`, drain, remove and reconnect hosts, in-cluster Android emulator pods, app upload by hash, and the Appium capabilities the farm accepts. Use when the user wants mobile or device testing on Hearth, wants more iOS capacity, a host is offline or unreachable, a device pool shows no READY devices, or an Appium session is refused.
---

# Devices on Hearth

Appium clients use the same `/wd/hub` as Selenium. With `platformName` Android or iOS, the
gateway picks a device from a device pool, installs the app, and opens an Appium session.

iOS capacity grows by adding Macs, not Kubernetes nodes. Adding one is one command on the farm side
and one pasted line on the Mac.

Docs: https://test-zeus-ai.github.io/testzeus-hearth/guide/hosts/ and
https://test-zeus-ai.github.io/testzeus-hearth/guide/devices/

## Rules

- Join codes and agent tokens are secrets. Show the join command only to the user who asked for
  it, never commit it or paste it into issues; it works once, for one hour. Never print a host's
  token (`~/.config/hearth-agent/`, mode 0600).
- Adding, changing, draining or removing hosts and pools changes shared infrastructure: show the
  command and get a yes first. `hearth hosts remove` stops sessions still running on that host.
- Host commands need an **admin** team's key (`403 not_admin` otherwise). The chart's `default`
  team is admin; `hearth keys create <team> --admin` makes another.
- A Mac host is single-tenant: simulators share one user account. Say so if the user plans to mix
  teams with different trust on one Mac.

## 1. Decide where devices come from

| Need | Source |
| --- | --- |
| iOS simulators | A Mac with Xcode, added with `hearth hosts add` (the only option) |
| Android, cluster nodes have `/dev/kvm` (bare metal or nested virtualisation) | Emulator pods: `cluster:` on a DevicePool in the chart values (section 5) |
| Android, no KVM in the cluster | A Mac or a Linux host with KVM, added with `hearth hosts add` |

## 2. Prepare the Mac

| | iOS | Android (optional) |
| --- | --- | --- |
| Host | macOS with Xcode and at least one iOS simulator runtime | macOS, or Linux with KVM |
| Tools | `xcrun simctl`, `plutil` (come with Xcode) | Android SDK (`platform-tools`, `emulator`, `build-tools`), an AVD |
| Appium | `appium` with the `xcuitest` driver | `appium` with the `uiautomator2` driver |
| Other | A prebuilt WebDriverAgent (recommended) | `ffmpeg` for the live view |

Check on the Mac:

```bash
xcrun simctl list runtimes            # at least one iOS runtime
appium --version && appium driver list --installed
```

Simulators need a logged-in user: the agent runs as a login service of that user.

## 3. Add the Mac

From a machine with the CLI (or the web UI's **Hosts** page):

```bash
hearth hosts add mac-1            # --like mac-0 copies another Mac's devices; --wait waits for it
```

It prints one line to run in Terminal on the Mac:

```bash
curl -fsSL <farm>/join.sh | sh -s -- <farm> <join-code>
```

That installs `hearth-agent` if missing, trades the code for the host's own token, saves
`~/.config/hearth-agent/agent.toml`, and starts the agent as a login service (macOS LaunchAgent,
Linux systemd user unit). Log: `~/Library/Logs/hearth-agent/agent.log`.

The `<farm>` URL must be one the Mac can open: for a remote farm, run `hearth hosts add` with
`--url https://<farm address>` (or `HEARTH_URL`), not `localhost`.

The farm calls the agent back on port 4800, at the Mac's address on the route to the farm (for a
farm on `localhost`, such as kind on the same Mac, at `host.docker.internal`). If the farm reaches
the Mac by another address (NAT, VPN, tunnel), add `--advertise http://<address>:4800` to the
pasted line.

## 4. Choose its simulators

```bash
hearth hosts devices mac-1        # iOS runtimes, device types and AVDs the Mac has, and capacity
hearth hosts plan mac-1 "iPhone 17@iOS 27.2=3" "iPad Air 11-inch (M4)@iOS 27.2=1"
hearth hosts plan mac-1 android:Pixel_8_API_35=2 "iPhone 17@iOS 27.2=2"
hearth hosts plan mac-1 pool:iphone-17-ios-27-2=4     # a pool the farm already has
hearth hosts plan mac-1 --clear                        # no devices
```

- A plan replaces the whole previous plan. The farm makes a pool per device kind (e.g.
  `iphone-17-ios-27-2`); `"... as my-pool"` names it. Other Macs with the same line share the pool.
- Capacity: 2 cores and 3 GiB per device, with 4 GiB kept for macOS. A plan that does not fit is
  refused with `plan_does_not_fit`.
- The first simulator of a device type takes a few minutes (golden boot). Busy devices finish
  their session before they are removed.

Verify: `hearth hosts` (status `online`, devices), then `hearth status` (pool `READY` >= 1).

## Manage hosts

| Task | Command |
| --- | --- |
| See all hosts, capacity use, unreachable ones | `hearth hosts`, `hearth hosts show mac-1` |
| Another Mac like mac-1 | `hearth hosts add mac-2 --like mac-1` |
| Maintenance: no new sessions, running ones finish | `hearth hosts drain mac-1` (status `drained` = safe to switch off) |
| Back in service | `hearth hosts resume mac-1` |
| Reconnect (reinstalled Mac, new disk, moved) | `hearth hosts join-code mac-1` (alias `reconnect`), paste the new line |
| Remove (revokes its token) | `hearth hosts drain mac-1`, wait for `drained`, `hearth hosts remove mac-1`; on the Mac `hearth-agent uninstall` |

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| `waiting` | The join line was not run, or the code expired (1 hour): `hearth hosts join-code <host>` |
| `bad_join_code` on the Mac | Code used or expired: make a new one |
| `UNREACHABLE` / `reachError` | The farm cannot call `http://<mac>:4800`: open the port in the macOS firewall, or rejoin with `--advertise http://<address>:4800` |
| `offline` | Mac asleep, rebooted to the login window, or agent stopped: log in; read `~/Library/Logs/hearth-agent/agent.log` |
| Runtime not in `hearth hosts devices` | Install it in Xcode > Settings > Components; the agent reports it within a minute |
| `plan_does_not_fit` | Fewer devices, a bigger Mac, or another Mac (`hearth hosts add mac-2 --like mac-1`) |
| `hearth status` hint: requests waiting with no free device | Add a Mac or more devices to that pool |
| `403 not_admin` | Use an admin team's key (`hearth keys create <team> --admin`) |

## 5. Upload the app

Devices never download apps from URLs. Upload once, use the hash:

```bash
hearth app upload app-debug.apk               # Android: .apk
hearth app upload MyApp.app.zip               # iOS simulator: a zipped .app (not .ipa)
```

It prints `hearth:app:<sha256>`. Same bytes, same reference: uploading again is harmless. Apps
belong to the uploading team. Limits: 2 GiB; names of letters, digits, spaces, `.`, `-`, `_`.
For iOS, build for the simulator (`xcodebuild -sdk iphonesimulator ...`) and zip the `.app`.

## 6. Appium capabilities

```json
{
  "platformName": "Android",
  "appium:automationName": "UiAutomator2",
  "appium:app": "hearth:app:9f2c...",
  "appium:deviceName": "Pixel",
  "appium:platformVersion": "15",
  "hearth:options": { "pool": "pixel8" }
}
```

How a device is picked: `hearth:options.pool` by name; otherwise pools of that platform whose
`deviceName` contains `appium:deviceName` (case-insensitive) and whose `osVersion` equals or starts
with `appium:platformVersion`; the highest `osVersion` wins.

The farm drops capabilities that touch the host or fetch things (`udid`, `app` URLs, `otherApps`,
ports, `webDriverAgentUrl`, `derivedDataPath`, `avd`, `adb*`, `chromedriverExecutable`, keystore
fields, prebuilt WDA paths, ...) and adds the device's own. It blocks `install_app`, `push_file`,
`pull_file` and `mobile: shell`, `mobile: installApp` and similar host commands
(`403 unsupported operation`). Other `mobile:` commands work.

Authenticate like Selenium: basic auth with user `hearth` and the key as password, or
`Authorization: Bearer $HEARTH_KEY` (WebdriverIO `headers`). Examples:
https://test-zeus-ai.github.io/testzeus-hearth/guide/devices/#connect

## 7. After the session

`driver.quit()` ends it; the agent uploads `video.mp4` and `device.log` and resets the device
(Android: clean snapshot; iOS: a fresh clone). For failures, use the `hearth-debug-session` skill.

## Advanced: in-cluster emulators and hosts in the chart values

Android emulator pods (nodes with `/dev/kvm`) are declared in the chart values; they run
**privileged** from the `hearth-android:35` image (`linux/amd64`, API 35), so put them on dedicated
nodes:

```yaml
devicePools:
  - name: pixel8
    platform: android
    deviceName: Pixel 8
    osVersion: "15"
    cluster: { warm: 1, nodeSelector: { hearth.testzeus.com/kvm: "true" } }
```

Hosts can also be listed under `agents:` in the values, with a token from
`hearth agent-token <host>` and a hand-written `agent.toml` (the older way). They show in
`hearth hosts` as source `config` and are read-only there. See
https://test-zeus-ai.github.io/testzeus-hearth/guide/agents/
