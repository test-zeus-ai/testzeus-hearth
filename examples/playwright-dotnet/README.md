# Playwright (.NET)

```bash
export HEARTH_URL=http://localhost:8080 HEARTH_KEY=hth_...
dotnet run              # Chromium
dotnet run -- firefox   # or webkit
```

Needs the .NET 8 SDK or newer. No `playwright.ps1 install` is needed: the browsers are on the farm.
Keep `Microsoft.Playwright` on the farm's `major.minor` (1.65 here).
