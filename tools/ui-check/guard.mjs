/**
 * Network guard for headless Playwright UI checks of a tsuburu server.
 *
 * A UI check must never make the server fetch works, covers or pages, must
 * never press the switches that download updates, models or packs, hand data
 * over or quit, and the browser must never reach any host but the local
 * server. A page rendering a fixture with a placeholder work id is enough to
 * make the server fetch a real cover, so the guard decides by route, not by
 * what the check intends to open, and blocks every local path it does not
 * know (fail closed).
 *
 * Plain JavaScript with no imports, so a check script can copy or import it
 * without adding Playwright (or anything else) to this repository.
 */

/** Answered from this machine's own data; never reaches another host. */
export const LOCAL = 'local'
/** Reaches hitomi (or another host) for works, or hands work data to the page. */
export const CONTENT = 'content'
/** Asks hitomi to search; allowed only with `allow: ['search']`. */
export const SEARCH = 'search'

/**
 * Switches a check must not press unless it names them in `allow`.
 * Each name maps to what pressing it does.
 */
export const ACTIONS = Object.freeze({
  'update.check': 'asks the release listing for a newer version',
  'update.apply': 'downloads and installs an update',
  'update.allow': 'opens the phone screen that allows installing the update',
  'model.enable': 'downloads the multi-GB local model',
  'pack.download': 'downloads the published dialogue corpus',
  'backup.handover': 'hands a backup or shard files to the platform share sheet or file manager',
  'backup.import': 'takes in a backup, shard files or a corpus directory',
  quit: 'stops the server',
})

/**
 * Every route the server answers, with what each method does. Paths use the
 * axum syntax of `crates/tsuburu-server/src/lib.rs`, so the test can compare
 * this table with the router. `HEAD` follows `GET`, as axum's `get()` does.
 *
 * `opens` marks the content routes that `allow: ['content']` opens for the one
 * check gallery: `id` (the path names it), `ids` (the `ids` query is exactly
 * it) or `image` (the file is one of its pages or its cover).
 * `shell` marks the app's own files, served by the router's fallback.
 */
export const SERVER_ROUTES = Object.freeze(
  [
    { path: '/', methods: { GET: LOCAL }, why: 'app shell', shell: true },
    { path: '/index.html', methods: { GET: LOCAL }, why: 'app shell', shell: true },
    { path: '/favicon.ico', methods: { GET: LOCAL }, why: 'browser icon probe; answered with the shell', shell: true },
    { path: '/assets/{file}', methods: { GET: LOCAL }, why: 'embedded script and style', shell: true },

    { path: '/api/search', methods: { GET: SEARCH }, why: 'searches hitomi' },
    { path: '/api/cards', methods: { GET: CONTENT }, why: 'fetches work details from hitomi', opens: 'ids' },
    { path: '/api/words', methods: { GET: SEARCH }, why: 'asks hitomi for tag list sizes' },
    { path: '/api/refresh', methods: { POST: LOCAL }, why: 'drops cached answers' },
    { path: '/api/gallery/{id}', methods: { GET: CONTENT }, why: 'fetches work details from hitomi', opens: 'id' },
    { path: '/api/favorites', methods: { GET: LOCAL }, why: 'stored favorites' },
    { path: '/api/favorites/{id}', methods: { PUT: LOCAL, DELETE: LOCAL }, why: 'stores what the page sends' },
    { path: '/api/folders', methods: { GET: LOCAL, POST: LOCAL }, why: 'stored shelves' },
    { path: '/api/folders/name/{name}', methods: { DELETE: LOCAL }, why: 'stored shelves' },
    { path: '/api/folders/{id}', methods: { PUT: LOCAL }, why: 'stored shelves' },
    { path: '/api/history', methods: { GET: LOCAL, DELETE: LOCAL }, why: 'stored history' },
    { path: '/api/kept', methods: { GET: LOCAL, DELETE: LOCAL }, why: 'count of kept cards' },
    { path: '/api/hidden', methods: { GET: LOCAL, PUT: LOCAL }, why: 'stored tag list; resolved only by later searches' },
    { path: '/api/home', methods: { GET: LOCAL, PUT: LOCAL }, why: 'stored tag list; resolved only by later searches' },
    { path: '/api/history/{id}', methods: { PUT: LOCAL }, why: 'stores what the page sends' },
    { path: '/api/traces', methods: { GET: LOCAL }, why: 'stored recent searches and scroll places' },
    { path: '/api/traces/searches', methods: { POST: LOCAL, DELETE: LOCAL }, why: 'stored recent searches' },
    { path: '/api/traces/results', methods: { PUT: LOCAL }, why: 'stores what the page sends' },
    { path: '/api/traces/scroll', methods: { PUT: LOCAL }, why: 'stores what the page sends' },
    { path: '/api/traces/import', methods: { POST: 'backup.import' }, why: 'takes in traces from a backup' },
    { path: '/api/artists/following', methods: { GET: LOCAL }, why: 'stored followed artists' },
    { path: '/api/artists/{name}', methods: { GET: CONTENT }, why: "an artist's works, from hitomi without a snapshot" },
    { path: '/api/series/{name}', methods: { GET: CONTENT }, why: "a series' works, from hitomi" },
    { path: '/api/artists/{name}/follow', methods: { PUT: LOCAL, DELETE: LOCAL }, why: 'stored followed artists' },
    { path: '/api/keywords/search', methods: { GET: CONTENT }, why: 'works by keyword' },
    { path: '/api/keywords/{id}', methods: { GET: CONTENT }, why: "a work's keywords", opens: 'id' },
    { path: '/api/keywords/{id}/near', methods: { GET: CONTENT }, why: 'other works near this one' },
    { path: '/api/meta/status', methods: { GET: LOCAL }, why: 'snapshot size' },
    { path: '/api/meta/search', methods: { GET: CONTENT }, why: 'works from the snapshot' },
    { path: '/api/dialogue/status', methods: { GET: CONTENT }, why: "asks hitomi's popularity and type lists" },
    {
      path: '/api/dialogue/corpus',
      methods: { GET: LOCAL, POST: 'pack.download' },
      why: 'corpus state; POST downloads it',
    },
    { path: '/api/dialogue/settings', methods: { PUT: CONTENT }, why: 'can start the sweep that fetches works and pages' },
    { path: '/api/dialogue/search', methods: { GET: CONTENT }, why: 'scenes from works; resolves hidden and home tags on hitomi' },
    { path: '/api/dialogue/phrase', methods: { GET: CONTENT }, why: 'scenes from works; resolves hidden and home tags on hitomi' },
    { path: '/api/dialogue/pack', methods: { GET: LOCAL, PUT: LOCAL }, why: 'stored embedding server address' },
    { path: '/api/dialogue/pack/check', methods: { GET: CONTENT }, why: "sends a work's text to the embedding server" },
    { path: '/api/update', methods: { GET: LOCAL }, why: 'updater state' },
    { path: '/api/update/check', methods: { POST: 'update.check' }, why: 'asks for a newer version' },
    { path: '/api/update/apply', methods: { POST: 'update.apply' }, why: 'downloads an update' },
    { path: '/api/update/allow', methods: { POST: 'update.allow' }, why: 'opens the install permission screen' },
    { path: '/api/update/settings', methods: { PUT: LOCAL }, why: 'stored switch' },
    { path: '/api/quit', methods: { GET: LOCAL, POST: 'quit' }, why: 'quit state; POST stops the server' },
    { path: '/api/model', methods: { GET: LOCAL }, why: 'model state' },
    { path: '/api/model/enable', methods: { POST: 'model.enable' }, why: 'downloads the model' },
    { path: '/api/model/disable', methods: { POST: LOCAL }, why: 'stops the local model' },
    { path: '/api/dialogue/stored', methods: { GET: CONTENT, DELETE: LOCAL }, why: 'text kept from works; DELETE forgets it' },
    { path: '/api/dialogue/stored/{id}', methods: { DELETE: LOCAL }, why: 'forgets kept text' },
    { path: '/api/dialogue/enqueue', methods: { POST: CONTENT }, why: 'queues works for recognition' },
    { path: '/api/dialogue/hunt', methods: { POST: CONTENT }, why: 'searches hitomi and queues works' },
    { path: '/api/dialogue/import-artifact', methods: { POST: 'backup.import' }, why: 'imports a corpus directory' },
    { path: '/api/dialogue/export', methods: { POST: LOCAL }, why: 'writes shard files into the data dir' },
    { path: '/api/dialogue/shards', methods: { GET: LOCAL }, why: 'shard file names' },
    { path: '/api/dialogue/shards/{name}', methods: { GET: CONTENT }, why: 'a shard file: text kept from works' },
    { path: '/api/dialogue/shards/hand-over', methods: { POST: 'backup.handover' }, why: 'hands shard files over' },
    { path: '/api/handoff', methods: { GET: LOCAL, POST: 'backup.handover' }, why: 'hand-over mode; POST hands a backup over' },
    { path: '/api/dialogue/import', methods: { POST: 'backup.import' }, why: 'imports a shard file' },
    { path: '/api/downloads', methods: { GET: LOCAL }, why: 'stored downloads' },
    { path: '/api/downloads/search', methods: { GET: CONTENT }, why: 'fetches tags of stored works from hitomi' },
    {
      path: '/api/downloads/{id}',
      methods: { POST: CONTENT, GET: LOCAL, DELETE: LOCAL },
      why: 'POST fetches every page; GET and DELETE are the stored copy',
      opens: 'id',
    },
    { path: '/img/{file}', methods: { GET: CONTENT }, why: 'page image from hitomi', opens: 'image' },
    { path: '/tn/{file}', methods: { GET: CONTENT }, why: 'cover thumbnail from hitomi', opens: 'image' },
    { path: '/tn/wide/{file}', methods: { GET: CONTENT }, why: 'wide cover from hitomi', opens: 'image' },
  ].map((entry) => Object.freeze({ ...entry, matcher: compilePath(entry.path) })),
)

/** Hash routes every check may open: they list settings or local records only. */
export const OPENABLE_HASH_ROUTES = Object.freeze(['/settings', '/favorites', '/history', '/downloads'])

const WEB_PROTOCOLS = new Set(['http:', 'https:', 'ws:', 'wss:'])
const SERVER_PROTOCOLS = new Set(['http:', 'https:'])
const GRANTS = new Set([CONTENT, SEARCH, ...Object.keys(ACTIONS)])
const GALLERY_ID = /^(0|[1-9]\d*)$/
const IMAGE_FILE = /^([0-9a-f]{64})\.[a-z0-9]+$/
/** Answers that name the check gallery's page and cover hashes. */
const DETAIL_ROUTES = new Set(['/api/gallery/{id}', '/api/cards'])
const IMAGE_PATH = /\/(?:img|tn|tn\/wide)\/([0-9a-f]{64})\./g

/** Contexts set up by this module, with the server and policy they were given. */
const guarded = new WeakMap()

function compilePath(path) {
  const params = (path.match(/\{[^}]+\}/g) ?? []).length
  const source = path
    .split(/\{[^}]+\}/)
    .map((piece) => piece.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'))
    .join('([^/]+)')
  return { pattern: new RegExp(`^${source}$`), params }
}

/**
 * The route the server would pick for a path: a static segment wins over a
 * parameter, as in axum.
 *
 * @param {string} pathname a URL's path, still percent-encoded
 * @returns {{ route: object, values: string[] } | null}
 */
export function matchRoute(pathname) {
  let best = null
  for (const route of SERVER_ROUTES) {
    const found = route.matcher.pattern.exec(pathname)
    if (found && (!best || route.matcher.params < best.route.matcher.params)) {
      best = { route, values: found.slice(1) }
    }
  }
  return best
}

/**
 * What one request is: `local`, `content`, `search`, an action name, or
 * `null` for a path or method the table does not know.
 *
 * @param {string} pathname
 * @param {string} method
 */
export function classify(pathname, method) {
  const found = matchRoute(pathname)
  if (!found) return { kind: null, found: null }
  const verb = method.toUpperCase()
  const methods = found.route.methods
  const kind = methods[verb] ?? (verb === 'HEAD' ? methods.GET : undefined) ?? null
  return { kind, found }
}

function emptyPolicy() {
  return { grants: new Set(), galleryId: null, imageHashes: new Set() }
}

function opensCheckGallery(target, found, verb, policy) {
  if (policy.galleryId === null || !found.route.opens) return false
  if (found.route.path === '/api/downloads/{id}' && verb !== 'POST') return false
  switch (found.route.opens) {
    case 'id':
      return found.values[0] === policy.galleryId
    case 'ids':
      return (target.searchParams.get('ids') ?? '').trim() === policy.galleryId
    case 'image': {
      const file = IMAGE_FILE.exec(found.values[0])
      return file !== null && policy.imageHashes.has(file[1])
    }
    default:
      return false
  }
}

/**
 * Why a request must not go out, or `null` when it may.
 *
 * @param {string} url the request URL
 * @param {string} method the HTTP method
 * @param {URL} server the local tsuburu server's address
 * @param {{ grants: Set<string>, galleryId: string | null, imageHashes: Set<string> }} [policy]
 *   what the check allowed; omitted means nothing beyond local routes
 * @returns {string | null}
 */
export function blockReason(url, method, server, policy = emptyPolicy()) {
  let target
  try {
    target = new URL(url)
  } catch {
    return 'unparsable URL'
  }
  if (!WEB_PROTOCOLS.has(target.protocol)) return `protocol ${target.protocol}`
  if (target.host !== server.host) return `foreign host ${target.host}`
  const verb = method.toUpperCase()
  const { kind, found } = classify(target.pathname, verb)
  if (!found) return `unclassified path ${target.pathname}`
  if (kind === null) return `unclassified method ${verb} on ${found.route.path}`
  if (kind === LOCAL) return null
  if (kind === SEARCH) return policy.grants.has(SEARCH) ? null : `search: ${found.route.path}`
  if (kind === CONTENT) {
    return opensCheckGallery(target, found, verb, policy) ? null : `content: ${found.route.path}`
  }
  return policy.grants.has(kind) ? null : `action ${kind}: ${found.route.path}`
}

function parseServer(serverUrl) {
  let server
  try {
    server = new URL(serverUrl)
  } catch {
    throw new Error(`serverUrl is not a URL: ${serverUrl}`)
  }
  if (!SERVER_PROTOCOLS.has(server.protocol)) {
    throw new Error(`serverUrl must start with http:// or https://, got ${serverUrl}`)
  }
  return server
}

function makePolicy(allow, galleryId) {
  if (!Array.isArray(allow)) throw new Error('allow must be an array of names')
  for (const name of allow) {
    if (!GRANTS.has(name)) {
      throw new Error(`unknown allow name ${JSON.stringify(name)}; known: ${[...GRANTS].join(', ')}`)
    }
  }
  const grants = new Set(allow)
  const wantsContent = grants.has(CONTENT)
  if (wantsContent !== (galleryId !== undefined)) {
    throw new Error("allow: ['content'] and galleryId go together: pass both or neither")
  }
  if (!wantsContent) return { grants, galleryId: null, imageHashes: new Set() }
  const id = String(galleryId).trim()
  if (!GALLERY_ID.test(id)) throw new Error(`galleryId must be a work number, got ${JSON.stringify(galleryId)}`)
  return { grants, galleryId: id, imageHashes: new Set() }
}

function learnsImages(url, method, server, policy) {
  if (policy.galleryId === null) return false
  const target = new URL(url)
  if (target.host !== server.host) return false
  const found = matchRoute(target.pathname)
  return found !== null && DETAIL_ROUTES.has(found.route.path)
}

/**
 * Installs the guard on a Playwright `BrowserContext` before any page opens.
 * Prefer {@link newGuardedContext}, which also blocks service workers.
 *
 * @param {import('playwright').BrowserContext} context a context with no pages yet
 * @param {{ serverUrl: string, allow?: string[], galleryId?: string | number }} options
 *   `serverUrl` is the address printed on the "tsuburu is running at" line.
 *   `allow` names what this check really tests: `content` (with `galleryId`,
 *   the id read at run time from the gitignored check file), `search`, or
 *   names from {@link ACTIONS}.
 * @returns {Promise<{ aborted: object[], leaked: object[] }>} live lists of
 *   blocked requests and of responses that arrived although the guard would
 *   block them; a check asserts both
 * @throws {Error} if the context already has a page or was guarded before,
 *   Playwright has no `routeWebSocket`, `serverUrl` is not an http(s) URL, or
 *   `allow` names something unknown
 */
export async function guardContext(context, { serverUrl, allow = [], galleryId } = {}) {
  if (context.pages().length > 0) {
    throw new Error('guardContext must run before any page is opened in the context')
  }
  if (guarded.has(context)) throw new Error('this context is already guarded')
  if (typeof context.routeWebSocket !== 'function') {
    throw new Error('this Playwright has no routeWebSocket, so WebSockets cannot be guarded; use 1.48 or later')
  }
  const server = parseServer(serverUrl)
  const policy = makePolicy(allow, galleryId)
  const aborted = []
  const leaked = []

  await context.route('**/*', async (route) => {
    const request = route.request()
    const reason = blockReason(request.url(), request.method(), server, policy)
    if (reason !== null) {
      aborted.push({ url: request.url(), method: request.method(), reason })
      await route.abort('blockedbyclient')
      return
    }
    if (!learnsImages(request.url(), request.method(), server, policy)) {
      await route.fallback()
      return
    }
    // The check gallery's page and cover hashes are only known from its
    // details; reading them here, before the page sees the answer, is what
    // lets its images through and no other work's.
    const response = await route.fetch()
    const body = await response.text()
    for (const [, hash] of body.matchAll(IMAGE_PATH)) policy.imageHashes.add(hash)
    await route.fulfill({ response, body })
  })
  await context.routeWebSocket(/.*/, (socket) => {
    const reason = blockReason(socket.url(), 'GET', server, policy)
    if (reason === null) {
      socket.connectToServer()
      return
    }
    aborted.push({ url: socket.url(), method: 'WEBSOCKET', reason })
    socket.close()
  })
  context.on('response', (response) => {
    const request = response.request()
    const url = request.url()
    if (url.startsWith('data:') || url.startsWith('blob:')) return
    const reason = blockReason(url, request.method(), server, policy)
    if (reason !== null) leaked.push({ url, method: request.method(), status: response.status(), reason })
  })
  guarded.set(context, { server, policy })
  return { aborted, leaked }
}

/**
 * Creates a guarded context: `browser.newContext({ ...options, serviceWorkers:
 * 'block' })` with {@link guardContext} installed before any page exists.
 *
 * @param {import('playwright').Browser} browser
 * @param {{ serverUrl: string, allow?: string[], galleryId?: string | number } & object} options
 *   the guard's options; everything else goes to `browser.newContext`
 * @returns {Promise<{ context: import('playwright').BrowserContext, aborted: object[], leaked: object[] }>}
 * @throws {Error} as {@link guardContext}; the context is closed first
 */
export async function newGuardedContext(browser, { serverUrl, allow, galleryId, ...options } = {}) {
  const context = await browser.newContext({ ...options, serviceWorkers: 'block' })
  try {
    const lists = await guardContext(context, { serverUrl, allow, galleryId })
    return { context, ...lists }
  } catch (error) {
    await context.close()
    throw error
  }
}

/**
 * Whether a check may open this address. Without grants only
 * {@link OPENABLE_HASH_ROUTES}; `content` adds the check gallery's screen
 * (`#/g/<galleryId>`), `search` adds the search screen (`#/`).
 *
 * @param {string} url
 * @param {{ grants: Set<string>, galleryId: string | null }} [policy]
 * @returns {boolean}
 */
export function isOpenable(url, policy = emptyPolicy()) {
  let target
  try {
    target = new URL(url)
  } catch {
    return false
  }
  const [path] = target.hash.replace(/^#/, '').split('?', 1)
  if (OPENABLE_HASH_ROUTES.includes(path)) return true
  if (policy.grants.has(SEARCH) && (path === '' || path === '/')) return true
  return policy.galleryId !== null && path === `/g/${policy.galleryId}`
}

/**
 * Opens a new page at `url` in a guarded context, refusing addresses that
 * show works the check did not allow.
 *
 * @param {import('playwright').BrowserContext} context a context from
 *   {@link newGuardedContext} or {@link guardContext}
 * @param {string} url an address on the guarded server
 * @returns {Promise<import('playwright').Page>}
 * @throws {Error} if the context is not guarded, the address is on another
 *   origin or path, or it shows works
 */
export async function openChecked(context, url) {
  const record = guarded.get(context)
  if (!record) throw new Error('openChecked needs a context from newGuardedContext or guardContext')
  let target
  try {
    target = new URL(url)
  } catch {
    throw new Error(`openChecked refuses ${url}: not a URL`)
  }
  if (target.origin !== record.server.origin || target.pathname !== '/') {
    throw new Error(`openChecked refuses ${url}: only the app at ${record.server.origin}/ may be opened`)
  }
  if (!isOpenable(url, record.policy)) {
    throw new Error(`openChecked refuses ${url}: only ${OPENABLE_HASH_ROUTES.join(', ')} may be opened`)
  }
  const page = await context.newPage()
  await page.goto(url)
  return page
}
