# Examples

Small, runnable clients for a Hearth farm. Each one reads two environment variables:

```bash
export HEARTH_URL=http://localhost:8080   # the farm, as http(s)://; examples derive ws(s):// from it
export HEARTH_KEY=hth_...                 # a team's API key: `hearth key`
```

`hearth up local` prints both. Never commit a key; keep it in your CI's secret store.

| Example | Client | Run |
| --- | --- | --- |
| [`playwright-node`](playwright-node) | Playwright Test 1.65 | `npm install && npx playwright test` |
| [`playwright-python`](playwright-python) | Playwright 1.65 + pytest | `pip install -r requirements.txt && pytest` |
| [`playwright-java`](playwright-java) | Playwright 1.65 + JUnit (Maven) | `mvn test` |
| [`playwright-dotnet`](playwright-dotnet) | Microsoft.Playwright 1.65 | `dotnet run` |
| [`selenium-python`](selenium-python) | Selenium 4 + pytest | `pip install -r requirements.txt && pytest` |
| [`selenium-java`](selenium-java) | Selenium 4 + JUnit (Maven) | `mvn test` |
| [`selenium-node`](selenium-node) | selenium-webdriver 4 | `npm install && npm start` |
| [`appium-python`](appium-python) | Appium Python client + pytest, Android and iOS | `pip install -r requirements.txt && pytest` |
| [`appium-node`](appium-node) | WebdriverIO 10 | `npm install && npm start` |
| [`hercules`](hercules) | [Hercules](https://github.com/test-zeus-ai/testzeus-hercules), the open-source QA agent | `hercules run login.feature ...`, then `hercules cloud run <run-id> --cloud hearth` |

The Playwright examples need a client whose `major.minor` matches a pool on the farm (1.65 for the
default chart). The Appium examples need a device pool with devices and an uploaded app; see
[Mobile devices](https://test-zeus-ai.github.io/testzeus-hearth/guide/devices/).
