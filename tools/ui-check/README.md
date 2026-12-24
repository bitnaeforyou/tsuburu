# UI check guard

`guard.mjs` keeps a headless Playwright UI check of a tsuburu server from
loading any work. A screen that only lists settings or local records can still
ask the server for a cover (a History or Favorites entry renders its
thumbnail), and the server fetches that cover from upstream. The guard blocks
those requests in the browser before they reach the server.

It has no dependencies. The check script brings its own Playwright (for
example the official Playwright image); this repository does not depend on it.

## Use

```js
import { chromium } from 'playwright'
import { guardContext, openChecked } from './guard.mjs'

const browser = await chromium.launch() // headless
// Service workers make requests that context.route never sees.
const context = await browser.newContext({ serviceWorkers: 'block' })
// serverUrl is the address on the "tsuburu is running at" line.
const { aborted } = await guardContext(context, { serverUrl })

const page = await openChecked(context, `${serverUrl}#/settings`)
// ... drive the screen, read UI text ...

console.log(JSON.stringify(aborted))
await browser.close()
```

- Call `guardContext` right after `newContext`. It throws if the context
  already has a page.
- Open pages only with `openChecked`. It throws for any address other than
  `#/settings`, `#/favorites`, `#/history` and `#/downloads`. The search
  screen (`#/`, also a bare address), results, artist, series, keyword and
  gallery or reader screens are refused.
- Do not add `context.route` or `page.route` handlers after the guard that
  fulfill or continue requests: Playwright runs the latest handler first, so
  such a handler would bypass the guard.
- `aborted` lists every blocked request as `{ url, method, reason }`. Print
  or assert on it in the check report; a non-empty list is expected when a
  screen holds entries with covers, and it shows nothing was loaded.

## What it blocks

Every request whose host is not the server's own host and port, and every
non-web protocol. On the server's host, these routes (from
`crates/tsuburu-server/src/lib.rs`), since each one fetches from upstream:

| Route | Methods | Fetches |
|---|---|---|
| `/tn/...` (also `/tn/wide/...`) | all | cover thumbnails |
| `/img/...` | all | page images |
| `/api/gallery`, `/api/gallery/{id}` | all | work details |
| `/api/cards` | all | card details for listed ids |
| `/api/search` | all | search results |
| `/api/artists/{name}` | GET | an artist's works (`/following` and `/follow` stay open) |
| `/api/series/{name}` | all | a series' works |
| `/api/downloads/{id}` | POST | starts fetching a work's pages |
| `/api/dialogue/enqueue`, `/api/dialogue/hunt` | all | queue works for text recognition |

Server routes that never fetch works (settings, history, favorites, folders,
downloads list and status, dialogue status) pass, so those screens render. If
a new server route fetches works, add it to `CONTENT_ROUTES` with a test.

The guard does not stop the server from fetching on its own (for example a
background warm-up); it only stops the browser from asking for works.

## Test

```bash
node --test tools/ui-check/*.test.mjs
```

The test mocks the context and needs no browser.
