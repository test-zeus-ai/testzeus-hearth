# Appium with pytest (Python), Android and iOS

Needs a farm with device pools (`DevicePool`s) that have devices, from `hearth-agent` on a host or
in-cluster emulators, and your app uploaded. See [Mobile devices](https://test-zeus-ai.github.io/testzeus-hearth/guide/devices/).

```bash
export HEARTH_URL=http://localhost:8080 HEARTH_KEY=hth_...

# Upload once; each command prints the app's hearth:app:<sha256> reference.
export HEARTH_ANDROID_APP=$(hearth app upload app-debug.apk)
export HEARTH_IOS_APP=$(hearth app upload MyApp.app.zip)   # a simulator .app packed as .zip

python3 -m venv .venv && . .venv/bin/activate
pip install -r requirements.txt
pytest -v
```

A platform without an app reference is skipped. `HEARTH_ANDROID_POOL` and `HEARTH_IOS_POOL` pick a
device pool by name.
