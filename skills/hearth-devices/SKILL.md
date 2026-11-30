---
name: hearth-devices
description: Add Android emulators and iOS simulators to a Hearth farm and run Appium tests on them - DevicePool resources, in-cluster emulator pods, hearth-agent on Mac and Linux hosts (tokens, config, service, networking), app upload by hash, and the Appium capabilities the farm accepts. Use when the user wants mobile or device testing on Hearth, a device pool shows no READY devices, or an Appium session is refused.
---

# Devices on Hearth

Appium clients use the same `/wd/hub` as Selenium. With `platformName` Android or iOS, the
gateway picks a device from a **DevicePool**, installs the app, and opens an Appium session.

Docs: https://hearth.dev/guide/devices/ and https://hearth.dev/guide/agents/

## Rules

- Agent tokens are secrets. Never print them in chat or commit them; move them with
  `hearth agent-token <host> > file` into a file only the agent's user can read (`chmod 600`).
- Changing chart values, creating pools, and installing services on hosts are changes to shared
  infrastructure: show the change and get a yes first.
- A Mac host is single-tenant: simulators share one user account. Say so if the user plans to mix
  teams with different trust on one Mac.

## 1. Decide where devices come from

| Need | Source |
| --- | --- |
| iOS simulators | `hearth-agent` on a Mac with Xcode (the only option) |
| Android, cluster nodes have `/dev/kvm` (bare metal or nested virtualisation) | Emulator pods: `cluster:` on the DevicePool |
| Android, no KVM in the cluster | `hearth-agent` on a Linux host with KVM, or a Mac |

Check KVM on cluster nodes: emulator pods without it exit with
`no /dev/kvm: emulator pods need nodes with hardware virtualisation`.

## 2. Declare the pools (and hosts) in the chart values

Every pool must exist as a `DevicePool`; heartbeats for other names are refused
(`403 unknown_pool`). A device pool name may not also be a browser pool's name.

```yaml
agents:
  - host: mac-1                     # one entry per agent host; gives it a token
devicePools:
  - name: pixel8
    platform: android
    deviceName: Pixel 8
    osVersion: "15"
    cluster: { warm: 1, nodeSelector: { hearth.dev/kvm: "true" } }   # omit for agent hosts
  - name: iphone17-ios27
    platform: ios
    deviceName: iPhone 17
    osVersion: "27.2"
```

Other fields: `maxSessions` (10), `queueTimeoutSeconds` (300), `idleTimeoutSeconds` (300).
Emulator pods run **privileged** (for `/dev/kvm`) from the `hearth-android:35` image
(`linux/amd64`, API 35): put them on dedicated nodes.

Apply: `helm upgrade hearth oci://ghcr.io/hearth-dev/charts/hearth -n hearth -f values.yaml`
(or `hearth up local -f values.yaml` for a kind farm).

Check: `kubectl -n hearth get devicepools`.

## 3. Run an agent on a host (Mac or Linux)

Requirements:

| | Android | iOS |
| --- | --- | --- |
| Host | macOS, or Linux with KVM | macOS with Xcode and simulator runtimes |
| Tools | Android SDK (`platform-tools`, `emulator`, `build-tools`), an AVD | `xcrun simctl`, `plutil` |
| Appium | `appium` with the `uiautomator2` driver | `appium` with the `xcuitest` driver |
| Other | `ffmpeg` | A prebuilt WebDriverAgent (recommended) |

Check them on the host:

```bash
appium --version && appium driver list --installed
xcrun simctl list runtimes            # iOS
"$ANDROID_HOME/emulator/emulator" -list-avds   # Android
ffmpeg -version | head -1
```

Install the agent binary (it ships next to `hearth`):

```bash
curl -fsSL https://hearth.dev/install.sh | sh
hearth-agent --version
```

The token, from a machine with cluster access (release name `hearth`):

```bash
install -m 600 /dev/null ~/.config/hearth/agent-token   # create the folder first if needed
hearth agent-token mac-1 > ~/.config/hearth/agent-token
```

Config (`agent.toml`); `host` must match the token, `pool` names must match DevicePools:

```toml
gateway_url = "https://hearth.example.com"
agent_token_file = "/Users/ci/.config/hearth/agent-token"
host = "mac-1"
agent_url = "http://10.0.0.5:4800"   # an address gateway pods can reach; not localhost
listen = "0.0.0.0:4800"

[[devices]]
pool = "iphone17-ios27"
platform = "ios"
device_type = "iPhone 17"   # xcrun simctl list devicetypes
runtime = "iOS 27.2"        # xcrun simctl list runtimes
count = 2

[[devices]]
pool = "pixel8"
platform = "android"
avd = "hearth-pixel8"
count = 1
```

Run it in the foreground first, then under a LaunchAgent (macOS; simulators need a logged-in
user) or a systemd unit (Linux, user in the `kvm` group). Examples:
https://hearth.dev/guide/agents/#3-run-it

```bash
hearth-agent --config agent.toml
```

First start on iOS takes minutes per device type (golden simulator boot and settle). On Android,
the emulator boots and a clean snapshot is saved.

Networking: the agent dials the gateway (outbound only), and the gateway calls the agent's
`agent_url` (must be routable from gateway pods: private network, VPN or tunnel; loopback and
link-local are refused with `400 bad_agent_url`). For a kind farm on the same Mac, use
`agent_url = "http://host.docker.internal:4800"`.

Verify: `hearth status` shows the device pools with `READY` >= 1. If not, read the agent's log
for the gateway's answer:

| Answer | Fix |
| --- | --- |
| `401 bad_token` | Wrong token, or the Secret lacks the `hearth.dev/agent` label |
| `403 wrong_host` | `host` differs from the token's host |
| `403 wrong_device` | Device ids must start with `<host>-` (do not override them) |
| `403 unknown_pool` | Add the DevicePool with the same name and platform |
| `400 bad_agent_url` | Use an http(s) address gateway pods can route to |

## 4. Upload the app

Devices never download apps from URLs. Upload once, use the hash:

```bash
hearth app upload app-debug.apk               # Android: .apk
hearth app upload MyApp.app.zip               # iOS simulator: a zipped .app (not .ipa)
```

It prints `hearth:app:<sha256>`. Same bytes, same reference: uploading again is harmless. Apps
belong to the uploading team. Limits: 2 GiB; names of letters, digits, spaces, `.`, `-`, `_`.
For iOS, build for the simulator (`xcodebuild -sdk iphonesimulator ...`) and zip the `.app`.

## 5. Appium capabilities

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
https://hearth.dev/guide/devices/#connect

## 6. After the session

`driver.quit()` ends it; the agent uploads `video.mp4` and `device.log` and resets the device
(Android: clean snapshot; iOS: a fresh clone). For failures, use the `hearth-debug-session` skill.
