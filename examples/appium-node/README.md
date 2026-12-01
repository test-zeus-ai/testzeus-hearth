# Appium with WebdriverIO (Node.js)

Needs a farm with device pools that have devices, and your app uploaded (see
[Mobile devices](https://test-zeus-ai.github.io/testzeus-hearth/guide/devices/)).

```bash
export HEARTH_URL=http://localhost:8080 HEARTH_KEY=hth_...
export HEARTH_APP=$(hearth app upload app-debug.apk)   # or POST /api/apps, or the UI's Apps page
npm install
npm start                  # Android
node example.mjs ios       # iOS simulator
```

`HEARTH_POOL` picks a device pool by name. The key goes in an `Authorization: Bearer` header.
