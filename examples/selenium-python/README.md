# Selenium with pytest (Python)

Runs one test in Chrome and in Firefox through the farm's `/wd/hub`.

```bash
export HEARTH_URL=http://localhost:8080 HEARTH_KEY=hth_...
python3 -m venv .venv && . .venv/bin/activate
pip install -r requirements.txt
pytest -v
```

The key goes as the basic-auth password through Selenium's `ClientConfig`. Each test gets its own
session and pod; `driver.quit()` ends it. Watch it live in the farm's web UI.
