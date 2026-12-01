# Playwright with pytest (Python)

`conftest.py` overrides pytest-playwright's `browser` fixture to connect to the farm, so ordinary
`page` tests run there.

```bash
export HEARTH_URL=http://localhost:8080 HEARTH_KEY=hth_...
python3 -m venv .venv && . .venv/bin/activate
pip install -r requirements.txt
pytest                      # Chromium
pytest --browser firefox    # or webkit
```

No `playwright install` is needed: the browsers are on the farm. Keep `playwright` on the same
`major.minor` as the farm's pools (1.65 here).
