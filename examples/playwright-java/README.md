# Playwright with JUnit (Java, Maven)

```bash
export HEARTH_URL=http://localhost:8080 HEARTH_KEY=hth_...
mvn test                          # Chromium
HEARTH_ENGINE=firefox mvn test    # or webkit
```

Needs Java 17 or newer and Maven. Surefire sets `PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1`, because the
browsers are on the farm. Keep the `playwright` dependency on the farm's `major.minor` (1.64 here).
