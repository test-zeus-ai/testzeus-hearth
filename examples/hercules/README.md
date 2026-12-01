# Hercules on Hearth

[Hercules](https://github.com/test-zeus-ai/testzeus-hercules) is TestZeus's open-source QA agent:
write a test case in plain words or Gherkin, and it plans the case, runs it in a browser and checks
every expected outcome. Hearth is its first built-in cloud. Run a case with Hercules, then run the
passed run on your farm in any engine, with a named session, live view and a video.

`login.feature` signs in to [Swag Labs](https://www.saucedemo.com), a public demo shop, with its
published demo user.

## Run it

You need a farm (`hearth up local`, or any farm and its key) and
[uv](https://docs.astral.sh/uv/getting-started/installation/).

```bash
export HEARTH_URL=http://localhost:8080
export HEARTH_KEY="$(hearth key)"

uvx testzeus-hercules                       # installs `hercules`, sets up a browser and a model
echo "$HEARTH_KEY" | hercules cloud connect hearth --url "$HEARTH_URL"
hercules cloud check hearth                 # warns if no pool runs Hercules's Playwright version

hercules run login.feature --base-url https://www.saucedemo.com --json > result.json
RUN_ID="$(jq -r .run_id result.json)"

hercules cloud run "$RUN_ID" --cloud hearth                    # Chromium on the farm
hercules cloud run "$RUN_ID" --cloud hearth --browser firefox  # the same test in Firefox
hercules cloud run "$RUN_ID" --cloud hearth --browser webkit   # and WebKit
```

Each cloud run prints a link to its session on the farm (`<farm>/sessions/<id>`), named after the
case. Open it to watch, take control, or play the video. `hearth sessions` and
`GET /api/sessions?name=` find it too.

## In CI

```bash
hercules cloud bundle "$RUN_ID" --cloud hearth --out login-hearth.zip
```

The ZIP holds `tests/test_<case>.py`, `conftest.py`, `requirements.txt` and a README. In CI, unzip
it, `pip install -r requirements.txt`, and run `pytest tests` with `HEARTH_URL` and `HEARTH_KEY`
set (the key as a CI secret). `HEARTH_POOL` picks a pool other than the farm's default.

## Native apps

Set `"cloud": "hearth"` in a case's `mobile` section, with the app as a file in the project:

```json
"environment": {
  "mobile": {"platform": "android", "app": "apps/demo.apk", "cloud": "hearth"}
}
```

Hercules uploads the app to the farm (`hearth:app:<sha256>`) and runs on its Android emulators or
iOS simulators (`.app.zip`) through `/wd/hub`.

## More

- [QA agents](../../docs/guide/qa-agents.md): what a QA agent gets from Hearth, and other agents
- Hercules: [Running tests on clouds](https://github.com/test-zeus-ai/testzeus-hercules/blob/main/docs/guide/clouds.md#hearth-your-own-farm),
  [feature videos](https://github.com/test-zeus-ai/testzeus-hercules/blob/main/docs/guide/videos.md)
