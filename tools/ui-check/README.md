# UI check guard

`guard.mjs` keeps a headless Playwright UI check of a tsuburu server from
loading any work and from pressing switches that download, hand data over or
quit. A screen that only lists settings or local records can still ask the
server for a cover (a History or Favorites entry renders its thumbnail), and
the server fetches that cover from upstream. The guard blocks those requests
in the browser before they reach the server.

It has no dependencies. The check script brings its own Playwright (1.48 or
later, for `routeWebSocket`; for example the official Playwright image); this
repository does not depend on it.

## Use

Start the server with `--no-open --warm-levels 0` on an empty temporary data
dir, and read its address from the "tsuburu is running at" line.

```js
import assert from 'node:assert/strict'
import { chromium } from 'playwright'
import { newGuardedContext, openChecked, unexpectedAborts } from './guard.mjs'

const browser = await chromium.launch() // headless
const { context, aborted, leaked } = await newGuardedContext(browser, { serverUrl })

const page = await openChecked(context, `${serverUrl}#/settings`)
// ... drive the screen, read UI text ...
await page.close()

console.log(JSON.stringify({ aborted, leaked }))
// No response reached the server for a blocked route, and no abort is unexpected.
assert.deepEqual(leaked.filter((entry) => !entry.mocked), [])
assert.deepEqual(unexpectedAborts(aborted), [])
await browser.close()
```

- `newGuardedContext(browser, { serverUrl, allow, galleryId, ...options })`
  creates the context with `serviceWorkers: 'block'` (whatever `options`
  says; requests a service worker makes are not seen by `context.route`) and
  installs the guard before any page exists. Every other option goes to
  `browser.newContext`.
- `guardContext(context, { serverUrl, allow, galleryId })` installs the same
  guard on a context the script made itself, right after `newContext`. It
  throws if the context already has a page, so it cannot guard a persistent
  context (`launchPersistentContext` starts with a page) or
  `browser.newPage()`. Create that context with `serviceWorkers: 'block'`.
- Open pages only with `openChecked(context, url)`. It throws for a context
  the guard did not set up, for an address on another origin or path than the
  server's root, and for any screen other than `#/settings`, `#/favorites`,
  `#/history` and `#/downloads`. The search screen (`#/`, also a bare
  address), results, artist, series, keyword and gallery or reader screens are
  refused unless `allow` opens them (below); the refusal lists the screens
  this check may open. Each call opens a new page, and a page left open keeps
  polling and adds to `aborted`, so close the previous page before opening the
  next. A page whose navigation fails is closed before the error is thrown.
- `aborted` lists every blocked request as `{ url, method, reason }`. Some
  entries are expected: Settings polls `GET /api/dialogue/status` every few
  seconds (the search screen and the reader hint ask it too), and a screen
  with stored entries asks for their covers. `EXPECTED_SETTINGS_ABORTS` names
  the background requests the app makes on its own, and
  `unexpectedAborts(aborted)` returns every other entry; use it instead of a
  hand-written filter, which can hide a fixture's cover request.
- `leaked` lists every response that arrived although the guard would block
  its request, as `{ url, method, status, reason, mocked }`. `mocked: true`
  means no server answered it (a route fulfilled it, so nothing left the
  browser); answering a blocked route with a `page.route` fixture is allowed
  and lands here as mocked. Entries with `mocked: false` must be none. It catches
  a later route handler or service worker traffic that got past the guard
  (not `data:` and `blob:` loads, which are not network requests). A request
  that reached the server but never got a response is not seen.
- With `galleryId` set, the guard writes `<check-gallery>` in place of the id
  in every recorded URL, reason and error, and `openChecked` and the
  `galleryId` check never repeat an id they were given. Evidence in reports
  (`aborted`, `leaked`, logs, error text) must not contain the id; keep it out
  of anything the check prints by other means.
- The guard throws when Playwright has no `context.routeWebSocket`, since
  `context.route` does not see WebSockets.

### Allowing what a check really tests

By default only local routes pass. A check that tests one of the blocked
things names it in its code with `allow`; an unknown name throws.

- `allow: ['content'], galleryId`: the one fixed check gallery that
  `CLAUDE.md` "Check content" allows. Read the id at run time from the
  gitignored check file and pass it in; never write it into a script or a
  tracked file. Only requests naming that id pass: `GET /api/gallery/<id>`,
  `GET /api/cards?ids=<id>` (that id alone), `GET /api/keywords/<id>`, and
  `POST /api/downloads/<id>`. Its page and cover images (`/img/`, `/tn/`,
  `/tn/wide/`) pass once its details or card have named their hashes, which
  the guard reads from those answers before the page sees them, so open the
  gallery or its card first. `openChecked` then also opens `#/g/<id>`. Every
  other work stays blocked.
- `allow: ['search']`: `GET /api/search` and `GET /api/words`, and
  `openChecked` opens `#/`. Use neutral tags. Result cards and covers stay
  blocked (they are other works), so a search check sees counts and the
  screen's own text, not results.
- Action names, each blocked by default:

| Name | Route | What it does |
|---|---|---|
| `update.check` | `POST /api/update/check` | asks the release listing for a newer version |
| `update.apply` | `POST /api/update/apply` | downloads and installs an update |
| `update.allow` | `POST /api/update/allow` | opens the phone screen that allows installing |
| `model.enable` | `POST /api/model/enable` | downloads the multi-GB local model |
| `pack.download` | `POST /api/dialogue/corpus` | downloads the published dialogue corpus |
| `backup.handover` | `POST /api/handoff`, `POST /api/dialogue/shards/hand-over` | hands a backup or shard files over |
| `backup.import` | `POST /api/traces/import`, `POST /api/dialogue/import` | takes in a backup or a shard file |
| `corpus.import` | `POST /api/dialogue/import-artifact` | takes in a corpus directory by its path on the machine |
| `quit` | `POST /api/quit` | stops the server |

For example `newGuardedContext(browser, { serverUrl, allow: ['update.apply'] })`.

Restoring a backup through the UI also writes favorites and history through
local routes, which pass without any grant.

## What it blocks

- Every request to a host other than the server's own host and port, and any
  other protocol than http(s) and ws(s) that reaches the handler.
- On the server, every route and method in `SERVER_ROUTES`, which classifies
  each route of `crates/tsuburu-server/src/lib.rs` as one of:
  - `local`: answered from this machine's data (settings, favorites, history,
    folders, followed artists, recent searches, the downloads list, the
    states of the updater, model, corpus and quit switch, and
    `GET /api/dialogue/stored`, which lists the ids, page and line counts and
    sizes of kept text, no text, and never reaches hitomi). Passes.
  - `content`: reaches hitomi or another host for works, or hands work data
    to the page. Blocked, except the check gallery under `allow: ['content']`.
    This includes the cover and page images, work details and cards, artist
    and series works, keyword and snapshot searches, starting a download,
    `GET /api/downloads/search` (fetches tags of stored works),
    `PUT /api/dialogue/settings` (can start the sweep that fetches works and
    pages), `GET /api/dialogue/status` (asks hitomi's popularity and type
    lists), the dialogue searches (resolve hidden and home tags on hitomi),
    the recognition queue and hunt, the pack check (sends a work's text to the
    embedding server), `PUT /api/dialogue/pack` (sets the address recognised
    page text is later posted to), and the shard files.
  - `search`: `GET /api/search` and `GET /api/words`. Blocked unless
    `allow: ['search']`.
  - an action from the table above. Blocked unless named in `allow`.
- Every local path or method the table does not know (fail closed), including
  trailing-slash variants. Only `/`, `/index.html`, `/favicon.ico` and
  `/assets/*` of the app's own files pass.

When a route is added to the router, `guard.test.mjs` fails until the route
and each of its methods is classified in `SERVER_ROUTES`. Each method also
records its handler (`module::function`), and the test fails when `lib.rs`
points a route at another one. The test cannot see a change inside a
handler's body: when a `local` handler changes what it does, re-read it and
re-classify the route.

## What it does not cover

- Requests made with Playwright's API client (`context.request`,
  `page.request`) never pass through `context.route` or the tripwire. Do not
  use them to call any route that is not `local`.
- A `page.route` handler runs before every context handler, and a
  `context.route` handler added after the guard runs before it. Either one
  that fulfills or continues a request bypasses the guard; `leaked` shows
  both, and marks the fulfilled ones `mocked: true`.
- Fetches the server starts on its own: the update check at start, the warm
  levels (hence `--warm-levels 0`) and an indexing sweep left on in the data
  dir (hence an empty temporary data dir).

## Test

```bash
node --test tools/ui-check/*.test.mjs
```

The test mocks the context and needs no browser. It also reads
`crates/tsuburu-server/src/lib.rs` and fails when a route is not classified.
It is not part of the four verification commands in `CLAUDE.md`; run it as a
quick check whenever this folder or the router changes.
