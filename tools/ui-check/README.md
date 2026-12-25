# UI check guard

`guard.mjs` keeps a headless Playwright UI check of a tsuburu server from
loading any work and from pressing switches that download, hand data over or
quit. A screen that only lists settings or local records can still ask the
server for a cover (a History or Favorites entry renders its thumbnail), and
the server fetches that cover from upstream. The guard blocks those requests
in the browser before they reach the server.

It has no dependencies beyond Node's own modules. The check script brings its
own Playwright (1.48 or later, for `routeWebSocket`; for example the official
Playwright image); this repository does not depend on it. Import it from the
checkout, with `check-file-access.mjs` beside it: the content pass reads
`.agent-data/check-gallery.txt` two folders up from `guard.mjs`. Its only
source is that file in the Mac checkout (the one checkout on the Mac that
holds it, not a worktree), kept read-only there
(`chmod 444 .agent-data/check-gallery.txt`). A job on the build server gets it
by one transfer: send that one file from the Mac checkout into the job folder
with the job's other inputs, then mount it read-only into the container, for
example
`-v <job folder>/.agent-data/check-gallery.txt:/work/.agent-data/check-gallery.txt:ro`,
where `<job folder>` is the job's folder on the build server. That transfer is
its only write: nothing in the job creates or edits it, and it never holds a
fixture id (a fixture id goes to `mockedWorks`). The guard refuses the content
pass when the file is missing or when the running process can write it now
(`access(W_OK)` succeeds, probed in `check-file-access.mjs`): root can write a
file without write bits, so in a container as root with its default
capabilities only a `:ro` mount passes.

## Use

Start the server with `--no-open --warm-levels 0` on an empty temporary data
dir, and read its address from the "tsuburu is running at" line. The guard
takes only a loopback `serverUrl` (`localhost`, `127.x.x.x` or `[::1]`).

On a fresh profile the app shows its age gate in place of every screen until
`localStorage` holds `tsuburu.age` = `ok` (`web/src/App.svelte` reads it once
at start). Set it with an init script before the first page, and assert a UI
text of the screen itself, so a check never runs green against the gate.

```js
import assert from 'node:assert/strict'
import { chromium } from 'playwright'
import { newGuardedContext, openChecked, summarize, unexpectedAborts } from './guard.mjs'

const browser = await chromium.launch() // headless
const { context, aborted, leaked, settled } = await newGuardedContext(browser, { serverUrl })
await context.addInitScript(() => localStorage.setItem('tsuburu.age', 'ok'))

const page = await openChecked(context, `${serverUrl}#/settings`)
// ... assert a UI text of Settings, drive the screen ...
await page.close()
await settled() // finishes the `mocked` marking of every response that arrived

// Counts by method and reason; the lists themselves hold URLs, and so would
// the diff of a failed assertion on them, so assert on the summaries.
console.log(JSON.stringify({ aborted: summarize(aborted), leaked: summarize(leaked) }))
// No response reached the server for a blocked route, and no abort is unexpected.
assert.deepEqual(summarize(leaked.filter((entry) => !entry.mocked)), [])
assert.deepEqual(summarize(unexpectedAborts(aborted)), [])
await browser.close()
```

- `newGuardedContext(browser, { serverUrl, allow, galleryId, mockedWorks, ...options })`
  creates the context with `serviceWorkers: 'block'` (whatever `options`
  says; requests a service worker makes are not seen by `context.route`) and
  installs the guard before any page exists. Every other option goes to
  `browser.newContext`.
- `guardContext(context, { serverUrl, allow, galleryId, mockedWorks })`
  installs the same guard on a context the script made itself, right after
  `newContext`. It throws if the context already has a page, so it cannot
  guard a persistent context (`launchPersistentContext` starts with a page) or
  `browser.newPage()`. Create that context with `serviceWorkers: 'block'`.
  Register nothing on the context before it (no `route`, no `page` listener),
  since a handler or listener added first runs outside the guard; prefer
  `newGuardedContext`, which leaves no such gap.
- Open pages only with `openChecked(context, url)`. It throws for a context
  the guard did not set up, for an address on another origin or path than the
  server's root, and for any screen other than `#/settings`, `#/favorites`,
  `#/history` and `#/downloads`. The search screen (`#/`, also a bare
  address), results, artist, series, keyword and gallery or reader screens are
  refused unless `allow` opens them (below); the refusal lists the screens
  this check may open. Each call opens a new page, and a page left open keeps
  polling and adds to `aborted`, so close the previous page before opening the
  next. A page whose navigation fails is closed before the error is thrown;
  the error does not quote the browser's message, which names the address.
- `aborted` lists every blocked request as `{ url, method, reason }`. Some
  entries are expected: Settings polls `GET /api/dialogue/status` every few
  seconds (the search screen and the reader hint ask it too), and a screen
  with stored entries asks for their covers. `EXPECTED_SETTINGS_ABORTS` names
  the background requests the app makes on its own, and
  `unexpectedAborts(aborted)` returns every other entry; use it instead of a
  hand-written filter, which can hide a fixture's cover request. A check that
  expects more names them by method and route pattern with `expectedAborts`,
  for example a gallery check under `allow: ['content']`, whose screen always
  asks for other works near this one:
  `unexpectedAborts(aborted, [...EXPECTED_SETTINGS_ABORTS, ...expectedAborts(['GET /api/keywords/{id}/near'])])`.
  A name that is not a blocked method and pattern of `SERVER_ROUTES` throws.
  A pattern covers that route for every work, so name only what the screen
  asks on its own.
- `leaked` lists every response that arrived although the guard would block
  its request, as `{ url, method, status, reason, mocked }`. An entry is
  listed as soon as its response arrives, as `mocked: false` until its server
  address is read; `await settled()` before asserting on it. `mocked: true`
  means a route handler answered it from a fixture: the response has no
  server address, and the handler neither fetched it nor fulfilled it with a
  real `response`. Answering a blocked route with a `page.route` fixture is
  allowed and lands here as mocked. A handler the check adds cannot
  `route.fetch()` or `route.continue()` a blocked request, also not through a
  `url` or `method` override: the guard aborts it and records it in
  `aborted`, and `fetch` throws with the reason as `summarize` quotes it.
  `route.fallback()` hands the request on to the guard's own handler.
- Entries of `leaked` with `mocked: false` must be none. The list catches a
  later route handler or service worker traffic that got past the guard (not
  `data:` and `blob:` loads, which are not network requests). A request that
  reached the server but never got a response is not seen.
- With `galleryId` set, the guard writes `<check-gallery>` in place of the id
  in every recorded URL, reason and error, and `openChecked` and the
  `galleryId` check never repeat an id they were given. Evidence in reports
  (`aborted`, `leaked`, logs, error text) must not contain the id; keep it out
  of anything the check prints by other means.
- Only that one id is masked. A recorded URL can carry any other work's id (a
  fixture's placeholder entry asks `/api/cards?ids=<id>`) or a cover hash, and
  so can a reason that quotes an unknown path, a host or an error. Reports
  quote `summarize(aborted)` and `summarize(leaked)`, never the lists or their
  URLs. A summary counts entries by method and reason (and `mocked`) and keeps
  only an allowlist: fixed words, route patterns, action names and known
  methods. A foreign host or protocol keeps its value only for a loopback
  address, and any other reason is cut to its fixed words or becomes
  `other reason`. Errors the guard throws quote reasons the same way, and
  `expectedAborts` names a rejected name by its position, not its text.
- The guard throws when Playwright has no `context.routeWebSocket`, since
  `context.route` does not see WebSockets.

### Allowing what a check really tests

By default only local routes pass. A check that tests one of the blocked
things names it in its code with `allow`; an unknown name throws.

- `allow: ['content'], galleryId`: the one fixed check gallery that
  `CLAUDE.md` "Check content" allows. Read the id at run time from the
  gitignored check file and pass it in; never write it into a script or a
  tracked file. The guard reads the same file and throws unless the two
  match, so a fixture id cannot get this pass (use `mockedWorks`). Only
  requests naming that id pass: `GET /api/gallery/<id>`,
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

### Mocked works

A check that renders a fixture work (a placeholder gallery under a fixture id
from a web test, or an obviously fake id such as `777000777`) names its ids in
`mockedWorks`, never as `galleryId`:

```js
const { context, aborted, leaked, settled } = await newGuardedContext(browser, { serverUrl, mockedWorks: [fixtureId] })
await context.addInitScript(() => localStorage.setItem('tsuburu.age', 'ok'))
await context.route('**/api/gallery/**', (route) => route.fulfill({ json: placeholderGallery }))
const page = await openChecked(context, `${serverUrl}#/g/${fixtureId}?p=0`)
```

End the check as in Use: `await settled()`, then both assertions. Every
fixture answer lands in `leaked`, so the `leaked` assertion is what shows a
handler that fulfilled with a real response.

`openChecked` then opens `#/g/<id>` for those ids, and the id gets no pass at
all: every request that names it, in a path segment or any query value, is
aborted and recorded as `mocked work: <route pattern>` unless the check's own
handler fulfills it, local routes such as `PUT /api/history/<id>` included.
Those aborts are never expected, so `unexpectedAborts` returns them: mock
every request the screen makes that names the id. A mock the check misses
therefore never reaches the server and fails the check.

Only the check gallery gets the content pass: `allow: ['content']` with a
`galleryId` that differs from the id in `.agent-data/check-gallery.txt`
throws, and so does a missing, writable or garbled check file.

## What it blocks

- Every request to a host other than the server's own host and port, and any
  other protocol than http(s) and ws(s) that reaches the handler.
- Routes are matched on the URL's path alone; the query and fragment are
  dropped. A path that is not exactly a known route (a trailing or doubled
  slash, `%2F` or `%2f` between segments, an encoded dot left in a segment) is
  unclassified and blocked. Encoded dot segments (`%2e%2e`) are resolved
  first, as the browser and the server resolve them, so they name the route
  they lead to.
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
points a route at another one, or when `crates/tsuburu/src/main.rs` adds a
route, layer, fallback or another router. The test cannot see a change inside a
handler's body: when a `local` handler changes what it does, re-read it and
re-classify the route.

## What it does not cover

- Requests made with Playwright's API client (`context.request`,
  `page.request`) never pass through `context.route` or the tripwire. Do not
  use them to call any route that is not `local`.
- A `page.route` handler runs before every context handler, and a
  `context.route` handler added after the guard runs before it. The guard
  wraps `route`, `unroute`, `unrouteAll` and `routeWebSocket` on the context
  and on every page (popups included), so such a handler cannot `fetch` or
  `continue` a blocked request, one that fulfills with a real `response` shows
  in `leaked` as `mocked: false`, and a WebSocket handler's
  `connectToServer()` closes and records a blocked socket and throws.
  `unroute` without a handler and `unrouteAll` remove only the check's own
  handlers, never the guard's (`unrouteAll` ignores `behavior`). A handler
  that fulfills a blocked request with a body it got elsewhere (for example
  from the API client above) is counted as mocked.
- Where the check file came from. The refusal proves only that the checking
  process cannot write the file now, not who wrote it: a file written earlier
  and then made read-only (`chmod 444` as a non-root user), one the job wrote
  in its folder before a `:ro` mount, or one replaced through a writable
  parent folder with its mode kept all pass. As a non-root user the check is
  only the mode bit; as root with its default capabilities in a container only
  a `:ro` mount passes. Keeping the file to its one source and one transfer
  (above) is the rule that covers this.
- The guard's own files. A changed `check-file-access.mjs` beside `guard.mjs`,
  or a copy of `guard.mjs` in another folder, switches the refusal off; the
  tests do this in a temporary folder. A check imports
  `tools/ui-check/guard.mjs` from the checkout, or from a job folder sent
  unchanged from it and mounted `:ro` into the check container.
- Fetches the server starts on its own: the update check at start, the warm
  levels (hence `--warm-levels 0`) and an indexing sweep left on in the data
  dir (hence an empty temporary data dir).

## Test

```bash
node --test tools/ui-check/*.test.mjs
```

The test mocks the context and needs no browser. It also reads
`crates/tsuburu-server/src/lib.rs` and fails when a route is not classified,
and `crates/tsuburu/src/main.rs` and fails when it adds a route, layer,
fallback or another router. Its temporary copies of `guard.mjs` get the real
`check-file-access.mjs` for the refusal of a writable file, and a stub that
answers read-only for the other content tests, so they pass as root and as any
other user; the real probe is also tested on its own.
CI runs it on the public mirror for every push of `main` and every pull
request. It is also a line of the verification commands in `CLAUDE.md`; run it
whenever this folder or the router changes.
