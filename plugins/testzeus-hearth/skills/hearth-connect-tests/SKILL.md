---
name: hearth-connect-tests
description: Point an existing Playwright, Selenium or Appium test suite at a Hearth farm - environment variables, Playwright version matching, connect code for Node, Python, Java and .NET, and CI setup for GitHub Actions and GitLab CI. Use when the user wants their tests to run on Hearth, sees a version mismatch (`428 no_pool`), or wants Hearth in CI.
---

# Connect a test suite to Hearth

Goal: the user's existing tests run on the farm with the smallest possible change, reading the
farm's URL and key from the environment.

Docs: https://test-zeus-ai.github.io/testzeus-hearth/guide/playwright/, https://test-zeus-ai.github.io/testzeus-hearth/guide/selenium/,
https://test-zeus-ai.github.io/testzeus-hearth/guide/devices/

## Rules

- Read `HEARTH_URL` and `HEARTH_KEY` from the environment. Never hard-code a key, never print it,
  never commit it. Prefer sending the key in a header over `?token=` in a URL (URLs end up in
  logs).
- Keep local runs working: switch to the farm only when `HEARTH_URL` is set.
- Change config files, not individual tests.

## 1. Look first

```bash
ls package.json pyproject.toml requirements*.txt pom.xml build.gradle* *.csproj 2>/dev/null
ls playwright.config.* wdio.conf.* conftest.py 2>/dev/null
npx playwright --version 2>/dev/null; pip show playwright 2>/dev/null | grep -i ^version
hearth status        # pools, their engines and Playwright versions
hearth doctor        # is the farm reachable with a key?
```

If `hearth doctor` reports no farm or no key, set them up first (the `hearth-setup` skill), or
ask the user to set `HEARTH_URL` and `HEARTH_KEY` in their own terminal.

`hearth connect` prints the connection settings for this farm (URL per protocol and the pools'
versions); use it to confirm the endpoints below.

## 2. Match the Playwright version

Client and farm must share `major.minor`. The gateway reads it from the client's `User-Agent`
and refuses a mismatch before connecting:
`this farm runs Playwright 1.65 for chromium, not 1.60; use a matching client version`
(`428 no_pool`).

1. Read the farm's versions: the `ENGINE/DEVICE` column of `hearth status`.
2. Compare with the project's client (`@playwright/test` / `playwright` in `package.json`,
   `playwright` in Python, `com.microsoft.playwright` in Maven, `Microsoft.Playwright` in .NET).
3. If they differ, either pin the client to the farm's `major.minor` (ask first: it changes the
   project's dependency) or ask the farm's operator to add a pool for the project's version
   (https://test-zeus-ai.github.io/testzeus-hearth/guide/pools-and-scaling/). Do not pass `?version=` to force a mismatched
   pool.

## 3. Wire the client

Endpoints, on the one farm URL (`ws`/`wss` for Playwright and CDP):

| Client | Endpoint | Key |
| --- | --- | --- |
| Playwright | `/playwright/chromium`, `/playwright/firefox`, `/playwright/webkit` | `Authorization: Bearer` header |
| CDP (`connectOverCDP`) | `/cdp/chromium` | `?token=` (no header option in most clients) |
| Selenium | `/wd/hub` (`chrome` or `firefox`) | basic-auth password, user `hearth` |
| Appium | `/wd/hub` with `platformName` Android or iOS | basic-auth password or bearer header |

### Playwright Test (Node)

In `playwright.config.ts`, keep everything else and add `connectOptions` when `HEARTH_URL` is set:

```ts
import { defineConfig, devices } from "@playwright/test";

const farm = process.env.HEARTH_URL?.replace(/^http/, "ws");
const connect = (engine: "chromium" | "firefox" | "webkit") =>
  farm
    ? {
        // Playwright Test asks for headless unless told otherwise; headless farm sessions have no
        // video and no live view.
        headless: false,
        connectOptions: {
          wsEndpoint: `${farm}/playwright/${engine}`,
          headers: { Authorization: `Bearer ${process.env.HEARTH_KEY}`, "x-hearth-name": `e2e ${engine}` },
          timeout: 180_000, // longer than the pool's queue timeout (120 s by default)
        },
      }
    : {};

export default defineConfig({
  projects: [
    { name: "chromium", use: { ...devices["Desktop Chrome"], ...connect("chromium") } },
    { name: "firefox", use: { ...devices["Desktop Firefox"], ...connect("firefox") } },
    { name: "webkit", use: { ...devices["Desktop Safari"], ...connect("webkit") } },
  ],
});
```

Each worker's browser is one farm session. Keep `workers` at or below the team's limit
(`hearth status` prints `N running of LIMIT`; no limit shown means none), with some headroom: a session's slot is
freed a few seconds after its browser closes (once its video is saved), and a worker over the limit
is refused at once with `429 team_limit`; it does not wait. Always set `headless: false`, or the sessions have no video.
To keep a headed session off the record, add the header `"x-hearth-video": "off"` (or `?video=off`).

### Python (pytest-playwright)

Override the `browser` fixture in `conftest.py`:

```python
import os
import pytest

@pytest.fixture(scope="session")
def browser(playwright, browser_name):
    url = os.environ.get("HEARTH_URL")
    if not url:
        b = getattr(playwright, browser_name).launch()
    else:
        b = getattr(playwright, browser_name).connect(
            f"{url.replace('http', 'ws', 1)}/playwright/{browser_name}",
            headers={"Authorization": f"Bearer {os.environ['HEARTH_KEY']}"},
            timeout=180_000,
        )
    yield b
    b.close()
```

### Java and .NET Playwright

`playwright.chromium().connect(ws + "/playwright/chromium", new BrowserType.ConnectOptions().setHeaders(Map.of("Authorization", "Bearer " + key)))`
and `playwright.Chromium.ConnectAsync($"{ws}/playwright/chromium", new() { Headers = ... })`.
Full examples: https://test-zeus-ai.github.io/testzeus-hearth/guide/playwright/.

### Selenium

Point the remote driver at `$HEARTH_URL/wd/hub` with the key as the basic-auth password:

```js
// selenium-webdriver (Node)
const hub = process.env.HEARTH_URL.replace("://", `://hearth:${process.env.HEARTH_KEY}@`) + "/wd/hub";
const driver = await new Builder().usingServer(hub).forBrowser("chrome").build();
```

```python
from selenium.webdriver.remote.client_config import ClientConfig
hub = os.environ["HEARTH_URL"] + "/wd/hub"
config = ClientConfig(remote_server_addr=hub, username="hearth", password=os.environ["HEARTH_KEY"])
driver = webdriver.Remote(command_executor=hub, options=webdriver.ChromeOptions(), client_config=config)
```

Always `driver.quit()` (in `finally` or a teardown): a session without `quit()` holds a slot until
the 5-minute idle timeout. `browserVersion` and `platformName` are ignored for browsers; pick a
pool with `"hearth:options": {"pool": "<name>"}` if the farm has several. `"video": "off"` in the same
object turns the recording off (browsers only).

### Appium

Same `/wd/hub`. Apps must be uploaded first and referenced by hash; see the `hearth-devices`
skill. Capabilities the farm owns (`udid`, ports, `app` URLs, ...) are dropped.

## 4. Run one test

```bash
npx playwright test --project chromium -g "<one fast test>"     # or: pytest -k <one test>
```

Then check it reached the farm: `hearth sessions` lists the session with `state` `done`. Its video is in the web UI at `$HEARTH_URL/sessions/<id>`. If it
failed, use the `hearth-debug-session` skill.

## 5. CI

Tell the user to add a secret `HEARTH_KEY` (and `HEARTH_URL` as a variable) in their CI settings.
Do not add secrets yourself. The farm URL must be reachable from the CI runners (Ingress or load
balancer, not `localhost`).

### GitHub Actions

```yaml
jobs:
  e2e:
    runs-on: ubuntu-latest
    env:
      HEARTH_URL: ${{ vars.HEARTH_URL }}
      HEARTH_KEY: ${{ secrets.HEARTH_KEY }}
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with: { node-version: 22 }
      - run: npm ci
      # No `npx playwright install`: browsers run on the farm.
      - run: npx playwright test --workers 8
```

### GitLab CI

```yaml
e2e:
  image: node:22
  variables:
    HEARTH_URL: https://hearth.example.com   # HEARTH_KEY: a masked, protected CI/CD variable
  script:
    - npm ci
    - npx playwright test --workers 8
```

### A farm per CI run (kind)

On a runner with Docker, the job can start its own farm: install the CLI as the install guide
shows (https://test-zeus-ai.github.io/testzeus-hearth/guide/install/), run `hearth up local`, and
give the tests `HEARTH_URL=http://localhost:8080` and the key that `hearth key` prints. This costs
several minutes of image pulls per run; a shared farm is faster.

## Checks before you finish

- [ ] Local runs without `HEARTH_URL` still work.
- [ ] No key in any committed file (`git grep -n hth_` finds nothing).
- [ ] One test passed on the farm and its session shows `done`.
- [ ] Client Playwright `major.minor` equals a farm pool's version.
