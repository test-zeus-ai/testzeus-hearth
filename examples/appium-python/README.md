# Appium with pytest (Python), Android and iOS

Needs a farm with device pools that have devices (agents on hosts, or in-cluster emulators) and
your app uploaded. See [Mobile devices](https://hearth.dev/guide/devices/).

```bash
export HEARTH_URL=http://localhost:8080 HEARTH_KEY=hth_...

# Upload once; the answer's "ref" is the reference.
curl -sS -X POST "$HEARTH_URL/api/apps" -H "Authorization: Bearer $HEARTH_KEY" \
  -H "x-filename: app-debug.apk" --data-binary @app-debug.apk
export HEARTH_ANDROID_APP=hearth:app:<sha256>
export HEARTH_IOS_APP=hearth:app:<sha256>      # a simulator .app packed as .zip

python3 -m venv .venv && . .venv/bin/activate
pip install -r requirements.txt
pytest -v
```

A platform without an app reference is skipped. `HEARTH_ANDROID_POOL` and `HEARTH_IOS_POOL` pick a
device pool by name.
