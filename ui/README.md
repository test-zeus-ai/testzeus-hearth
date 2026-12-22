# Hearth UI

The web UI of Hearth: sessions (live view, take control, recordings), pools, app uploads and
connect snippets. A small React + TypeScript single-page app built with Vite. No component kit, no
CDN: fonts are bundled, so it works offline inside a cluster.

## Develop

```bash
cd ui
npm install
npm run dev            # http://localhost:5173 with the mock API
```

`npm run dev` mounts a mock gateway (`mock/`) into Vite: realistic sessions, pools and apps, a fake
MJPEG live stream, a take-control WebSocket, uploads and artifacts. Sign in with the key
`hk_demo_0123456789abcdef` (or set `HEARTH_MOCK_KEY`).

To use a real gateway instead of the mock:

```bash
HEARTH_API=http://localhost:8080 npm run dev
```

## Test

```bash
npm run lint           # ESLint
npm run typecheck      # tsc, strict
npm test               # Vitest unit tests (formatting, filters, control mapping, snippets, router)
npx playwright install chromium   # once
npm run e2e            # Playwright against the production build + mock API
SCREENSHOTS=1 npx playwright test e2e/screenshots.spec.ts   # both themes at 360/768/1440 → screenshots/
```

## Build

```bash
npm run build          # → ui/dist
npm run size           # gzipped JS/CSS size, fails above 250 kB of JS
```

`dist/` holds `index.html`, hashed files under `assets/`, the logos and `theme-boot.js`. Asset
paths are relative.

The build also writes a `.br` and a `.gz` copy next to each text file (`scripts/compress.mjs`). The
gateway sends one of those to browsers that accept it, and the plain file to the rest.

## How the gateway serves it

- Serve `ui/dist` at `/`. Any `GET` that is not under `/api`, `/playwright`, `/cdp`, `/wd` or another
  protocol route and matches no file answers `index.html` (SPA fallback), so `/sessions/<id>`,
  `/pools`, `/apps`, `/connect`, `/hosts` and `/hosts/<name>` work on reload.
- `index.html` should be sent with `Cache-Control: no-cache`; `assets/*` are content-hashed and can
  be cached for a year.
- Routes resolve against `<base href="/">` in `index.html`. To mount the UI under a prefix, rewrite
  that tag. API calls always go to `/api` on the same origin.
- The page needs no inline script, so a strict CSP works: `default-src 'self'; img-src 'self' data:;
  media-src 'self'; connect-src 'self'; style-src 'self'; font-src 'self'`.

### API the UI uses

All JSON, same origin, cookie auth after sign-in (`credentials: same-origin`). Errors are
`{"error":{"code","message"}}`; a `401` sends the user back to sign-in.

| Call | Used by |
| --- | --- |
| `POST /api/auth/login {"key"}` → `{team}` + HttpOnly cookie, `POST /api/auth/logout` | Sign in / out |
| `GET /api/me` | Boot (am I signed in?), team limits |
| `GET /api/sessions?limit=100` every 2 s while visible | Sessions |
| `GET /api/sessions/{id}`, `DELETE /api/sessions/{id}` | Session detail, Stop |
| `GET /api/sessions/{id}/live` (MJPEG) | Thumbnails (first 3 running), live view |
| WS `/api/sessions/{id}/control` | Take control |
| `GET /api/sessions/{id}/artifacts/{name}` | Video player, downloads |
| `GET /api/pools` | Pools, Connect |
| `GET /api/apps`, `POST /api/apps` (raw body, `x-filename`) | Apps |
| `GET /api/hosts` every 4 s, `GET /api/hosts/{name}`, `POST /api/hosts {name, like?}` | Hosts (admins only: `admin` from `/api/me`) |
| `POST /api/hosts/{name}/join-code`, `PUT /api/hosts/{name}/plan`, `POST …/drain`, `POST …/resume`, `DELETE /api/hosts/{name}` | Add a Mac, Reconnect, devices editor, Drain/Resume, Remove |

The API key typed at sign-in is held in memory only (to fill the Connect snippets); it is never
written to `localStorage`, `sessionStorage` or a cookie by the UI. Only the theme choice is stored.
A host's one-time join code lives only in the Add a Mac / Reconnect dialog while it is open.

## Layout

| Path | What |
| --- | --- |
| `src/lib` | API client, types, formatting, filters, control-event mapping, snippets, router, hooks |
| `src/components` | Ember mascot, layout, small shared pieces |
| `src/pages` | One folder or file per page |
| `src/styles` | Design tokens (`tokens.css`) and styles per area |
| `mock` | The mock gateway for dev and e2e |
| `e2e` | Playwright tests and the screenshot run |
| `public` | Logos (`hearth-light.svg`, `hearth-dark.svg`), favicon (`ember.svg`) |
