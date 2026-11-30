# Security

A browser farm runs code it did not write: every page a test opens is untrusted, and so is every
app uploaded to a device. This page says what Hearth protects, how, and what is left to you.

To report a vulnerability, see
[SECURITY.md](https://github.com/hearth-dev/hearth/blob/main/SECURITY.md).

## Threat model

| Who | What we assume |
| --- | --- |
| Pages and apps under test | Hostile. They may try to escape the browser, read other sessions, or reach your internal network |
| Holders of an API key | Trusted with their team's sessions, recordings and apps; not with other teams' |
| People with access to the cluster namespace | Trusted. They can read the key Secrets and the storage credentials |
| Device hosts | Trusted for the devices they report, not for other hosts' devices |

## Each session in its own pod

- A browser pod serves exactly one session and is then deleted. Cookies, storage, downloads and
  any compromise of the browser die with it.
- Browser pods run as a non-root user (`pwuser` in the Playwright image, UID 1000 in the WebDriver
  image), drop all Linux capabilities, forbid privilege escalation, mount no service account
  token and get no service environment variables.
- Each pod has its own CPU request and memory limit, so one heavy page cannot starve the others on
  the node.
- Browsers run with `--no-sandbox` where Chromium needs it inside a container: the pod boundary is
  the sandbox.

!!! note "Not built yet"
    A read-only root file system for browser pods is planned.

## Network policies

With `browser.networkPolicy.enabled: true` (the default), the chart adds two NetworkPolicies.
Your cluster's network plugin must enforce NetworkPolicy for them to have any effect.

**Browser pods**

- In: only from gateway pods, on port 3000.
- Out: to the bundled Redis and storage pods, to cluster DNS, and to any address **except**
  `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `169.254.0.0/16` (cloud metadata) and
  `100.64.0.0/10`.
- `browser.networkPolicy.allowCIDRs` adds private ranges the browsers may reach, for example a
  staging environment in your VPC. Keep that list narrow: any page a test opens can reach those
  ranges too.

**Emulator pods**

- In: only from gateway pods, on ports 4723 (Appium) and 4724 (agent).
- Out: to gateway pods, DNS and public addresses, with the same private ranges blocked.

The gateway, operator, Redis and storage pods have no NetworkPolicy from the chart. Add your own
if your cluster's defaults are open.

## The gateway and browser pods

- The gateway reaches a pod with a secret token that the pod made at start and registered in
  Redis. The pod answers `404` to any request without it, compared in constant time. There is no
  shared key between pods.
- Gateway and operator containers run as non-root with a read-only root file system and no
  capabilities. The gateway mounts no service account token. The operator's Role is limited to its
  namespace: read the Hearth resources, update their status, create and delete pods, read Secrets.

## API keys

- The operator publishes only the SHA-256 of each key to Redis. The gateway hashes what a client
  sends and looks up the hash. Plain keys live only in Kubernetes Secrets.
- Every API route is scoped to the caller's team. Another team's session, artifact or app answers
  `404`, the same as one that does not exist.
- Web UI sign-in turns a key into an HttpOnly, `SameSite=Strict` cookie that lasts 12 hours, marked
  `Secure` behind HTTPS (`X-Forwarded-Proto: https`). The UI never stores the key.
- Keys in URLs (`?token=`, `user:key@host`) can end up in proxy and CI logs. Use headers where your
  client allows, and serve the farm over TLS.
- Rotate a key by adding a second Secret for the team and deleting the old one; see
  [Teams and keys](teams-and-keys.md).

## Devices

- **Agent tokens are scoped to a host.** Each host gets its own token (Secret
  `<release>-agent-<host>`, hashed in Redis). A heartbeat must name that host, and every device id
  it reports must start with `<host>-`, so a compromised host cannot claim or hijack another
  host's devices. Artifact uploads are accepted only for sessions on that host's devices.
- **Agents never get storage or Redis credentials.** They download apps and upload artifacts
  through the gateway.
- **Apps by reference, never by URL.** `appium:app` must be a `hearth:app:<sha256>` of an app your
  team uploaded. Any other value is refused, so a device is never told to fetch from an address a
  client chose (no server-side request forgery through the farm).
- **Capabilities that point at host resources are stripped:** `appium:udid`,
  `appium:webDriverAgentUrl`, `appium:wdaLocalPort`, `appium:mjpegServerPort`,
  `appium:systemPort`, `appium:derivedDataPath`, `appium:chromedriverPort`, `appium:avd`. The
  device's own values replace them, so a client cannot point a session at another device or port.
- **Mac hosts are single-tenant.** Simulators on one Mac share its user account, keychain and file
  system. An app on one simulator is not strongly isolated from the others. Give teams with
  different trust levels separate hosts, and use the Mac for nothing else.
- The gateway calls a device's Appium without credentials. Allow the Appium and agent ports only
  from the cluster's egress addresses. See [Device agents on hosts](agents.md#3-networking).
- **Emulator pods are privileged** to use `/dev/kvm`. Run them on dedicated nodes with a
  `nodeSelector`.

## Take control

Anyone with a team's key can watch that team's running sessions and send mouse, keyboard and touch
input to them. Treat recordings and live views as being as sensitive as the pages your tests open:
test accounts, not real customer data.

## Artifacts

Recordings show everything on the screen, including what tests type into forms. Only the gateway
and the pods hold storage credentials, and the gateway serves an artifact only to the team that
owns the session. Set a lifecycle rule on the bucket; see [Artifacts](artifacts.md#retention).
