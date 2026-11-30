# Playwright Test (Node.js)

Runs a small Playwright Test suite on the farm's Chromium, Firefox and WebKit.

```bash
export HEARTH_URL=http://localhost:8080 HEARTH_KEY=hth_...
npm install
npx playwright test                    # all three engines
npx playwright test --project chromium # one engine
node connect.mjs firefox               # the smallest client, no test runner
```

No local browsers are needed: `playwright.config.mjs` sets `connectOptions`, so the built-in
`browser`, `context` and `page` fixtures use the farm. Keep `@playwright/test` on the same
`major.minor` as the farm's pools (1.64 here).
