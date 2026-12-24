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
 * Plain JavaScript that imports only Node's own modules, so a check script can
 * import it without adding Playwright (or anything else) to this repository.
 */

import { accessSync, constants as fsConstants, readFileSync } from 'node:fs'

/** Answered from this machine's own data; never reaches another host. */
export const LOCAL = 'local'
/** Reaches hitomi (or another host) for works, or hands work data to the page. */
export const CONTENT = 'content'
/** Asks hitomi to search; allowed only with `allow: ['search']`. */
export const SEARCH = 'search'
/** A request that names a mocked work; only the check's own mock may answer it. */
const MOCKED = 'mocked work'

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
  'backup.import': 'takes in a backup or a shard file',
  'corpus.import': 'takes in a corpus directory by its path on the machine',
  quit: 'stops the server',
})

/**
 * Every route the server answers, with what each method does. Paths use the
 * axum syntax of `crates/tsuburu-server/src/lib.rs`, so the test can compare
 * this table with the router. `HEAD` follows `GET`, as axum's `get()` does.
 *
 * `handlers` names the `module::function` each method calls in the router, so
 * the test fails when a classified route is pointed at another handler.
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

    { path: '/api/search', methods: { GET: SEARCH }, handlers: { GET: 'api::search' }, why: 'searches hitomi' },
    {
      path: '/api/cards',
      methods: { GET: CONTENT },
      handlers: { GET: 'api::cards' },
      why: 'fetches work details from hitomi',
      opens: 'ids',
    },
    {
      path: '/api/words',
      methods: { GET: SEARCH },
      handlers: { GET: 'api::words' },
      why: 'asks hitomi for tag list sizes',
    },
    { path: '/api/refresh', methods: { POST: LOCAL }, handlers: { POST: 'api::refresh' }, why: 'drops cached answers' },
    {
      path: '/api/gallery/{id}',
      methods: { GET: CONTENT },
      handlers: { GET: 'api::gallery' },
      why: 'fetches work details from hitomi',
      opens: 'id',
    },
    {
      path: '/api/favorites',
      methods: { GET: LOCAL },
      handlers: { GET: 'library::list_favorites' },
      why: 'stored favorites',
    },
    {
      path: '/api/favorites/{id}',
      methods: { PUT: LOCAL, DELETE: LOCAL },
      handlers: { PUT: 'library::add_favorite', DELETE: 'library::remove_favorite' },
      why: 'stores what the page sends',
    },
    {
      path: '/api/folders',
      methods: { GET: LOCAL, POST: LOCAL },
      handlers: { GET: 'library::list_folders', POST: 'library::add_folder' },
      why: 'stored shelves',
    },
    {
      path: '/api/folders/name/{name}',
      methods: { DELETE: LOCAL },
      handlers: { DELETE: 'library::remove_folder' },
      why: 'stored shelves',
    },
    {
      path: '/api/folders/{id}',
      methods: { PUT: LOCAL },
      handlers: { PUT: 'library::set_folder' },
      why: 'stored shelves',
    },
    {
      path: '/api/history',
      methods: { GET: LOCAL, DELETE: LOCAL },
      handlers: { GET: 'library::list_history', DELETE: 'library::clear_history' },
      why: 'stored history',
    },
    {
      path: '/api/kept',
      methods: { GET: LOCAL, DELETE: LOCAL },
      handlers: { GET: 'library::kept_cards', DELETE: 'library::forget_kept_cards' },
      why: 'count of kept cards',
    },
    {
      path: '/api/hidden',
      methods: { GET: LOCAL, PUT: LOCAL },
      handlers: { GET: 'library::hidden_tags', PUT: 'library::set_hidden_tags' },
      why: 'stored tag list; resolved only by later searches',
    },
    {
      path: '/api/home',
      methods: { GET: LOCAL, PUT: LOCAL },
      handlers: { GET: 'library::home_tags', PUT: 'library::set_home_tags' },
      why: 'stored tag list; resolved only by later searches',
    },
    {
      path: '/api/history/{id}',
      methods: { PUT: LOCAL },
      handlers: { PUT: 'library::record_progress' },
      why: 'stores what the page sends',
    },
    {
      path: '/api/traces',
      methods: { GET: LOCAL },
      handlers: { GET: 'traces::all' },
      why: 'stored recent searches and scroll places',
    },
    {
      path: '/api/traces/searches',
      methods: { POST: LOCAL, DELETE: LOCAL },
      handlers: { POST: 'traces::remember_search', DELETE: 'traces::forget_searches' },
      why: 'stored recent searches',
    },
    {
      path: '/api/traces/results',
      methods: { PUT: LOCAL },
      handlers: { PUT: 'traces::keep_results' },
      why: 'stores what the page sends',
    },
    {
      path: '/api/traces/scroll',
      methods: { PUT: LOCAL },
      handlers: { PUT: 'traces::mark_scroll' },
      why: 'stores what the page sends',
    },
    {
      path: '/api/traces/import',
      methods: { POST: 'backup.import' },
      handlers: { POST: 'traces::take_in' },
      why: 'takes in traces from a backup',
    },
    {
      path: '/api/artists/following',
      methods: { GET: LOCAL },
      handlers: { GET: 'artists::following' },
      why: 'stored followed artists',
    },
    {
      path: '/api/artists/{name}',
      methods: { GET: CONTENT },
      handlers: { GET: 'artists::works' },
      why: "an artist's works, from hitomi without a snapshot",
    },
    {
      path: '/api/series/{name}',
      methods: { GET: CONTENT },
      handlers: { GET: 'artists::series' },
      why: "a series' works, from hitomi",
    },
    {
      path: '/api/artists/{name}/follow',
      methods: { PUT: LOCAL, DELETE: LOCAL },
      handlers: { PUT: 'artists::follow', DELETE: 'artists::unfollow' },
      why: 'stored followed artists',
    },
    {
      path: '/api/keywords/search',
      methods: { GET: CONTENT },
      handlers: { GET: 'keywords::search' },
      why: 'works by keyword',
    },
    {
      path: '/api/keywords/{id}',
      methods: { GET: CONTENT },
      handlers: { GET: 'keywords::of' },
      why: "a work's keywords",
      opens: 'id',
    },
    {
      path: '/api/keywords/{id}/near',
      methods: { GET: CONTENT },
      handlers: { GET: 'keywords::near' },
      why: 'other works near this one',
    },
    { path: '/api/meta/status', methods: { GET: LOCAL }, handlers: { GET: 'meta::status' }, why: 'snapshot size' },
    {
      path: '/api/meta/search',
      methods: { GET: CONTENT },
      handlers: { GET: 'meta::search' },
      why: 'works from the snapshot',
    },
    {
      path: '/api/dialogue/status',
      methods: { GET: CONTENT },
      handlers: { GET: 'dialogue::status' },
      why: "asks hitomi's popularity and type lists",
    },
    {
      path: '/api/dialogue/corpus',
      methods: { GET: LOCAL, POST: 'pack.download' },
      handlers: { GET: 'dialogue::corpus_state', POST: 'dialogue::fetch_corpus' },
      why: 'corpus state; POST downloads it',
    },
    {
      path: '/api/dialogue/settings',
      methods: { PUT: CONTENT },
      handlers: { PUT: 'dialogue::update_settings' },
      why: 'can start the sweep that fetches works and pages',
    },
    {
      path: '/api/dialogue/search',
      methods: { GET: CONTENT },
      handlers: { GET: 'dialogue::search' },
      why: 'scenes from works; resolves hidden and home tags on hitomi',
    },
    {
      path: '/api/dialogue/phrase',
      methods: { GET: CONTENT },
      handlers: { GET: 'dialogue::phrase' },
      why: 'scenes from works; resolves hidden and home tags on hitomi',
    },
    {
      path: '/api/dialogue/pack',
      methods: { GET: LOCAL, PUT: CONTENT },
      handlers: { GET: 'dialogue::get_embedder', PUT: 'dialogue::set_embedder' },
      why: 'stored embedding server address; PUT sets where recognised page text is posted',
    },
    {
      path: '/api/dialogue/pack/check',
      methods: { GET: CONTENT },
      handlers: { GET: 'dialogue::check_pack' },
      why: "sends a work's text to the embedding server",
    },
    { path: '/api/update', methods: { GET: LOCAL }, handlers: { GET: 'update::state' }, why: 'updater state' },
    {
      path: '/api/update/check',
      methods: { POST: 'update.check' },
      handlers: { POST: 'update::check' },
      why: 'asks for a newer version',
    },
    {
      path: '/api/update/apply',
      methods: { POST: 'update.apply' },
      handlers: { POST: 'update::apply' },
      why: 'downloads an update',
    },
    {
      path: '/api/update/allow',
      methods: { POST: 'update.allow' },
      handlers: { POST: 'update::allow' },
      why: 'opens the install permission screen',
    },
    {
      path: '/api/update/settings',
      methods: { PUT: LOCAL },
      handlers: { PUT: 'update::set_settings' },
      why: 'stored switch',
    },
    {
      path: '/api/quit',
      methods: { GET: LOCAL, POST: 'quit' },
      handlers: { GET: 'quit::state', POST: 'quit::ask' },
      why: 'quit state; POST stops the server',
    },
    { path: '/api/model', methods: { GET: LOCAL }, handlers: { GET: 'dialogue::get_model' }, why: 'model state' },
    {
      path: '/api/model/enable',
      methods: { POST: 'model.enable' },
      handlers: { POST: 'dialogue::enable_model' },
      why: 'downloads the model',
    },
    {
      path: '/api/model/disable',
      methods: { POST: LOCAL },
      handlers: { POST: 'dialogue::disable_model' },
      why: 'stops the local model',
    },
    {
      path: '/api/dialogue/stored',
      methods: { GET: LOCAL, DELETE: LOCAL },
      handlers: { GET: 'dialogue::stored', DELETE: 'dialogue::forget_read' },
      why: 'local index of kept text: ids, page and line counts and sizes, no text; never reaches hitomi',
    },
    {
      path: '/api/dialogue/stored/{id}',
      methods: { DELETE: LOCAL },
      handlers: { DELETE: 'dialogue::forget' },
      why: 'forgets kept text',
    },
    {
      path: '/api/dialogue/enqueue',
      methods: { POST: CONTENT },
      handlers: { POST: 'dialogue::enqueue' },
      why: 'queues works for recognition',
    },
    {
      path: '/api/dialogue/hunt',
      methods: { POST: CONTENT },
      handlers: { POST: 'dialogue::hunt' },
      why: 'searches hitomi and queues works',
    },
    {
      path: '/api/dialogue/import-artifact',
      methods: { POST: 'corpus.import' },
      handlers: { POST: 'dialogue::import_artifact' },
      why: 'imports a corpus directory',
    },
    {
      path: '/api/dialogue/export',
      methods: { POST: LOCAL },
      handlers: { POST: 'dialogue::export' },
      why: 'writes shard files into the data dir',
    },
    {
      path: '/api/dialogue/shards',
      methods: { GET: LOCAL },
      handlers: { GET: 'dialogue::stored_shards' },
      why: 'shard file names',
    },
    {
      path: '/api/dialogue/shards/{name}',
      methods: { GET: CONTENT },
      handlers: { GET: 'dialogue::download_shard' },
      why: 'a shard file: text kept from works',
    },
    {
      path: '/api/dialogue/shards/hand-over',
      methods: { POST: 'backup.handover' },
      handlers: { POST: 'dialogue::hand_over_shards' },
      why: 'hands shard files over',
    },
    {
      path: '/api/handoff',
      methods: { GET: LOCAL, POST: 'backup.handover' },
      handlers: { GET: 'handoff::state', POST: 'handoff::take' },
      why: 'hand-over mode; POST hands a backup over',
    },
    {
      path: '/api/dialogue/import',
      methods: { POST: 'backup.import' },
      handlers: { POST: 'dialogue::import' },
      why: 'imports a shard file',
    },
    { path: '/api/downloads', methods: { GET: LOCAL }, handlers: { GET: 'downloads::list' }, why: 'stored downloads' },
    {
      path: '/api/downloads/search',
      methods: { GET: CONTENT },
      handlers: { GET: 'downloads::find' },
      why: 'fetches tags of stored works from hitomi',
    },
    {
      path: '/api/downloads/{id}',
      methods: { POST: CONTENT, GET: LOCAL, DELETE: LOCAL },
      handlers: { POST: 'downloads::start', GET: 'downloads::status', DELETE: 'downloads::remove' },
      why: 'POST fetches every page; GET and DELETE are the stored copy',
      opens: 'id',
    },
    {
      path: '/img/{file}',
      methods: { GET: CONTENT },
      handlers: { GET: 'proxy::image' },
      why: 'page image from hitomi',
      opens: 'image',
    },
    {
      path: '/tn/{file}',
      methods: { GET: CONTENT },
      handlers: { GET: 'proxy::thumbnail' },
      why: 'cover thumbnail from hitomi',
      opens: 'image',
    },
    {
      path: '/tn/wide/{file}',
      methods: { GET: CONTENT },
      handlers: { GET: 'proxy::wide_thumbnail' },
      why: 'wide cover from hitomi',
      opens: 'image',
    },
  ].map((entry) => Object.freeze({ ...entry, matcher: compilePath(entry.path) })),
)

/** Hash routes every check may open: they list settings or local records only. */
export const OPENABLE_HASH_ROUTES = Object.freeze(['/settings', '/favorites', '/history', '/downloads'])

/**
 * Requests the app makes on its own that the default guard aborts by design,
 * as `{ method, reason }` entries of `aborted`. Settings polls the dialogue
 * status (it asks hitomi where text recognition exists); the search screen and
 * the reader hint ask it too.
 */
export const EXPECTED_SETTINGS_ABORTS = expectedAborts(['GET /api/dialogue/status'])

/** Stands in for the check gallery id in everything the guard records or throws. */
export const CHECK_GALLERY_MARK = '<check-gallery>'

/** Stands in for a mocked work's id in the screens `openChecked` lists. */
export const MOCKED_WORK_MARK = '<mocked-work>'

/**
 * The gitignored file that holds the one check gallery id (`CLAUDE.md` "Check
 * content"). It is read beside this module, so only a checkout that carries it
 * can give the content pass, and only to that id.
 */
const CHECK_GALLERY_FILE = new URL('../../.agent-data/check-gallery.txt', import.meta.url)

const WEB_PROTOCOLS = new Set(['http:', 'https:', 'ws:', 'wss:'])
const SERVER_PROTOCOLS = new Set(['http:', 'https:'])
const GRANTS = new Set([CONTENT, SEARCH, ...Object.keys(ACTIONS)])
const GALLERY_ID = /^(0|[1-9]\d*)$/
/** Methods a summary or error may name; any other method text is the request's own. */
const KNOWN_METHODS = new Set([
  'GET',
  'HEAD',
  'POST',
  'PUT',
  'DELETE',
  'PATCH',
  'OPTIONS',
  'TRACE',
  'CONNECT',
  'WEBSOCKET',
])
const ROUTE_PATTERNS = new Set(SERVER_ROUTES.map((route) => route.path))
const LOOPBACK_HOST = /^(?:localhost|\[::1\]|127\.\d{1,3}\.\d{1,3}\.\d{1,3})$/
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
  const kind = routeKind(found.route.methods, method.toUpperCase()) ?? null
  return { kind, found }
}

function emptyPolicy() {
  return { grants: new Set(), galleryId: null, imageHashes: new Set(), mockedWorks: new Set() }
}

function decodedSegment(value) {
  try {
    return decodeURIComponent(value)
  } catch {
    return value
  }
}

/**
 * Whether a request names a mocked work, in a path parameter or in any query
 * value (`ids=777000777,777000778` names both). Such a request may only be
 * answered by the check's own mock, so the guard aborts every one that
 * reaches it.
 */
function namesMockedWork(target, found, policy) {
  if (policy.mockedWorks.size === 0) return false
  const named = found.values.map(decodedSegment)
  for (const value of target.searchParams.values()) named.push(...value.split(/[\s,]+/))
  return named.some((value) => policy.mockedWorks.has(value.trim()))
}

function opensCheckGallery(target, found, policy) {
  if (policy.galleryId === null || !found.route.opens) return false
  switch (found.route.opens) {
    case 'id':
      return found.values[0] === policy.galleryId
    case 'ids': {
      const ids = target.searchParams.getAll('ids')
      return ids.length === 1 && ids[0].trim() === policy.galleryId
    }
    case 'image': {
      const file = IMAGE_FILE.exec(found.values[0])
      return file !== null && policy.imageHashes.has(file[1])
    }
    default:
      return false
  }
}

/** The reason recorded for a blocked route of this kind; route patterns only, so it carries no id. */
function ruleReason(kind, path) {
  if (kind === MOCKED) return `mocked work: ${path}`
  if (kind === CONTENT) return `content: ${path}`
  if (kind === SEARCH) return `search: ${path}`
  return `action ${kind}: ${path}`
}

/**
 * Why a request must not go out, or `null` when it may.
 *
 * @param {string} url the request URL
 * @param {string} method the HTTP method
 * @param {URL} server the local tsuburu server's address
 * @param {{ grants: Set<string>, galleryId: string | null, imageHashes: Set<string>, mockedWorks: Set<string> }} [policy]
 *   what the check allowed; omitted means nothing beyond local routes
 * @returns {string | null}
 *
 * Only the URL's path decides the route: the query and fragment are dropped,
 * and a path that is not exactly a known route (a trailing or doubled slash,
 * an encoded slash between segments) is unclassified and blocked.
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
  if (namesMockedWork(target, found, policy)) return ruleReason(MOCKED, found.route.path)
  if (kind === LOCAL) return null
  if (kind === CONTENT) return opensCheckGallery(target, found, policy) ? null : ruleReason(kind, found.route.path)
  return policy.grants.has(kind) ? null : ruleReason(kind, found.route.path)
}

/**
 * Replaces the check gallery id with {@link CHECK_GALLERY_MARK} wherever it
 * stands as a whole number, so evidence pasted into a public report cannot
 * carry the gitignored id.
 *
 * @param {string} text
 * @param {string | null} galleryId
 * @returns {string}
 */
export function maskGalleryId(text, galleryId) {
  if (galleryId === null) return text
  return text.replace(new RegExp(`(?<!\\d)${galleryId}(?!\\d)`, 'g'), CHECK_GALLERY_MARK)
}

/**
 * Expected aborts named by route, for {@link unexpectedAborts}: each name is
 * a method and a route pattern from {@link SERVER_ROUTES}, for example
 * `'GET /api/keywords/{id}/near'`. A pattern names the route for every work,
 * so a name never carries an id.
 *
 * @param {string[]} names
 * @returns {readonly { method: string, reason: string }[]}
 * @throws {Error} for a name that is not a method and route pattern of the
 *   table, or names a `local` route, which the guard never aborts
 */
export function expectedAborts(names) {
  if (!Array.isArray(names)) throw new Error('expectedAborts takes an array of names')
  return Object.freeze(
    names.map((name, index) => {
      const [method, path, ...rest] = typeof name === 'string' ? name.split(' ') : []
      const route = rest.length === 0 ? SERVER_ROUTES.find((entry) => entry.path === path) : undefined
      const kind = route === undefined ? undefined : routeKind(route.methods, method)
      if (kind === undefined || kind === LOCAL) {
        // The name is not repeated: a rejected name may carry a concrete id.
        throw new Error(
          `not an expected abort: name ${index + 1} is not a blocked method and route pattern of SERVER_ROUTES`,
        )
      }
      return Object.freeze({ method, reason: ruleReason(kind, path) })
    }),
  )
}

/** The kind a route gives a method; `HEAD` follows `GET`, as in {@link classify}. */
function routeKind(methods, method) {
  if (Object.hasOwn(methods, method)) return methods[method]
  if (method === 'HEAD' && Object.hasOwn(methods, 'GET')) return methods.GET
  return undefined
}

/** Reasons whose rest quotes the request or an error, cut to these words. */
const CUT_REASONS = ['unclassified path', 'unclassified method', 'detail fetch failed', 'unparsable URL']
/** Stands in for a reason or method the allowlist does not know. */
const UNKNOWN_REASON = 'other reason'
const UNKNOWN_METHOD = 'other method'
const RULE_REASON = /^(?:content|search|mocked work|action ([a-z]+(?:\.[a-z]+)?)): (\S+)$/
const METHOD_REASON = /^unclassified method ([A-Z]+) on (\S+)$/
const PROTOCOL_REASON = /^protocol [a-z][a-z0-9+.-]*:$/

function loopbackHost(url) {
  try {
    const target = new URL(url)
    return LOOPBACK_HOST.test(target.hostname) ? target.host : null
  } catch {
    return null
  }
}

/**
 * A reason as a summary or error may quote it. Allowlist: reasons built from
 * fixed words, route patterns of the table and action names pass; a foreign
 * host or protocol keeps its value only for a loopback address; every other
 * reason is cut to its fixed words or becomes {@link UNKNOWN_REASON}.
 *
 * @param {string} reason a reason the guard recorded
 * @param {string} url the URL it was recorded for
 */
function quotableReason(reason, url) {
  const ruled = RULE_REASON.exec(reason)
  if (ruled) {
    const [, action, path] = ruled
    const knownAction = action === undefined || Object.hasOwn(ACTIONS, action)
    return knownAction && ROUTE_PATTERNS.has(path) ? reason : UNKNOWN_REASON
  }
  const method = METHOD_REASON.exec(reason)
  if (method && KNOWN_METHODS.has(method[1]) && ROUTE_PATTERNS.has(method[2])) return reason
  if (reason.startsWith('foreign host ')) {
    const host = loopbackHost(url)
    return host === null ? 'foreign host' : `foreign host ${host}`
  }
  if (reason.startsWith('protocol ')) {
    return PROTOCOL_REASON.test(reason) && loopbackHost(url) !== null ? reason : 'protocol'
  }
  const cut = (words) => reason === words || reason.startsWith(`${words} `) || reason.startsWith(`${words}:`)
  return CUT_REASONS.find(cut) ?? UNKNOWN_REASON
}

function quotableMethod(method) {
  return KNOWN_METHODS.has(method) ? method : UNKNOWN_METHOD
}

/**
 * Counts `aborted` or `leaked` entries by method and reason (and `mocked`,
 * for `leaked`), in the order they first appear. A URL can carry another
 * work's id or a cover hash, and so can the reasons that quote a path, a host
 * or an error, so the summary keeps only an allowlist: fixed words, route
 * patterns, action names and known methods, and the host of a loopback
 * address. Quote it in reports, not the lists.
 *
 * @param {{ method: string, reason: string, mocked?: boolean }[]} entries
 * @returns {{ method: string, reason: string, mocked?: boolean, count: number }[]}
 */
export function summarize(entries) {
  const groups = new Map()
  for (const entry of entries) {
    const line = { method: quotableMethod(entry.method), reason: quotableReason(entry.reason, entry.url) }
    if (entry.mocked !== undefined) line.mocked = entry.mocked
    const key = JSON.stringify(line)
    const group = groups.get(key) ?? { ...line, count: 0 }
    group.count += 1
    groups.set(key, group)
  }
  return [...groups.values()]
}

/**
 * The entries of `aborted` that are not expected background requests.
 *
 * @param {{ method: string, reason: string }[]} aborted the list the guard returned
 * @param {readonly { method: string, reason: string }[]} [expected] the
 *   default, or for example `[...EXPECTED_SETTINGS_ABORTS, ...expectedAborts(names)]`
 * @returns {object[]}
 */
export function unexpectedAborts(aborted, expected = EXPECTED_SETTINGS_ABORTS) {
  const isExpected = (entry) => expected.some((known) => known.method === entry.method && known.reason === entry.reason)
  return aborted.filter((entry) => !isExpected(entry))
}

function parseServer(serverUrl) {
  let server
  try {
    server = new URL(serverUrl)
  } catch {
    throw new Error('serverUrl is not a URL (the value is not shown)')
  }
  if (!SERVER_PROTOCOLS.has(server.protocol)) {
    throw new Error('serverUrl must start with http:// or https:// (the value is not shown)')
  }
  // The server binds loopback and the browser runs beside it; any other host
  // taken as the server would get the app shell and every local route.
  if (!LOOPBACK_HOST.test(server.hostname)) {
    throw new Error('serverUrl must be a loopback address: localhost, 127.x.x.x or [::1] (the value is not shown)')
  }
  return server
}

/** How to make the check file read-only, for both places a check runs. */
const READ_ONLY_HINT =
  'on the Mac checkout run `chmod 444 .agent-data/check-gallery.txt`; in a build server job mount ' +
  "the Mac checkout's file read-only (for example `-v <checkout>/.agent-data/check-gallery.txt:" +
  '/work/.agent-data/check-gallery.txt:ro`) and never write it from a script'

/** `access(W_OK)` failures that mean the file really is read-only for this process. */
const READ_ONLY_CODES = new Set(['EACCES', 'EPERM', 'EROFS'])

/**
 * Whether this process could write the check file. `access(W_OK)` answers for
 * the running user: root passes it on a file without write bits, but gets
 * EROFS on a read-only mount, so a mode check alone would accept a file root
 * can still rewrite.
 */
function canWrite(file) {
  try {
    accessSync(file, fsConstants.W_OK)
    return true
  } catch (error) {
    if (READ_ONLY_CODES.has(error.code)) return false
    throw new Error(`cannot tell whether .agent-data/check-gallery.txt is read-only (${error.code ?? 'unknown'})`)
  }
}

/**
 * The check gallery id from {@link CHECK_GALLERY_FILE}.
 *
 * @throws {Error} when the file is missing, writable by this process, or does
 *   not hold one work number; no message quotes the file's content
 */
function readCheckGallery() {
  let text
  try {
    text = readFileSync(CHECK_GALLERY_FILE, 'utf8')
  } catch (error) {
    const code = error.code ?? 'unreadable'
    throw new Error(
      `allow: ['content'] needs .agent-data/check-gallery.txt in this checkout (${code}); ` +
        `its only source is the file in the Mac checkout: ${READ_ONLY_HINT}; open a fixture id with mockedWorks`,
    )
  }
  // A file the check can write is a file its setup could have filled with a
  // fixture id, which would then get the content pass.
  if (canWrite(CHECK_GALLERY_FILE)) {
    throw new Error(`.agent-data/check-gallery.txt is writable by this process; make it read-only: ${READ_ONLY_HINT}`)
  }
  const id = text.trim()
  if (!GALLERY_ID.test(id)) throw new Error('.agent-data/check-gallery.txt does not hold one work number')
  return id
}

function workNumbers(mockedWorks) {
  if (!Array.isArray(mockedWorks)) throw new Error('mockedWorks must be an array of work numbers')
  const ids = mockedWorks.map((value) => String(value).trim())
  if (!ids.every((id) => GALLERY_ID.test(id))) {
    throw new Error('mockedWorks must hold work numbers only (the values are not shown)')
  }
  return new Set(ids)
}

function makePolicy(allow, galleryId, mockedWorks) {
  if (!Array.isArray(allow)) throw new Error('allow must be an array of names')
  allow.forEach((name, index) => {
    if (!GRANTS.has(name)) {
      // Named by position: a slip can put an id where a name belongs.
      throw new Error(`unknown allow name at position ${index + 1}; known: ${[...GRANTS].join(', ')}`)
    }
  })
  const grants = new Set(allow)
  const mocked = workNumbers(mockedWorks)
  const wantsContent = grants.has(CONTENT)
  if (wantsContent !== (galleryId !== undefined)) {
    throw new Error("allow: ['content'] and galleryId go together: pass both or neither")
  }
  if (!wantsContent) return { grants, galleryId: null, imageHashes: new Set(), mockedWorks: mocked }
  const id = String(galleryId).trim()
  if (!GALLERY_ID.test(id)) throw new Error('galleryId must be a work number (the value is not shown)')
  // A fixture or placeholder id given the content pass would let every request
  // a mock misses reach the server, so the pass goes to the check file's id only.
  if (id !== readCheckGallery()) {
    throw new Error(
      'galleryId is not the id in .agent-data/check-gallery.txt (the values are not shown); ' +
        'open a fixture id with mockedWorks instead',
    )
  }
  if (mocked.has(id)) throw new Error('the check gallery cannot also be a mocked work')
  return { grants, galleryId: id, imageHashes: new Set(), mockedWorks: mocked }
}

function learnsImages(url, server, policy) {
  if (policy.galleryId === null) return false
  const target = new URL(url)
  if (target.host !== server.host) return false
  const found = matchRoute(target.pathname)
  return found !== null && DETAIL_ROUTES.has(found.route.path)
}

function errorText(error) {
  return error instanceof Error ? error.message : String(error)
}

/**
 * A route for a handler the check added, whose `fetch` and `continue` obey
 * the guard. Both send the request on without passing the guard's own
 * handler, so without this a check's handler could reach any route.
 * `fulfill` with a `response` marks the request as answered by a server.
 * `fallback` needs nothing: it hands the request, overrides included, to the
 * next handler and finally to the guard's.
 */
function checkedRoute(route, rules) {
  const request = route.request()
  const refuse = async (options) => {
    const url = options?.url ?? request.url()
    const method = options?.method ?? request.method()
    const reason = blockReason(url, method, rules.server, rules.policy)
    if (reason === null) return null
    rules.recordAbort(url, method, reason)
    await route.abort('blockedbyclient')
    return reason
  }
  const overrides = {
    fetch: async (options) => {
      const reason = await refuse(options)
      if (reason !== null) {
        throw new Error(`the guard refused route.fetch: ${quotableReason(reason, options?.url ?? request.url())}`)
      }
      rules.answeredByServer.add(request)
      return route.fetch(options)
    },
    continue: async (options) => {
      if ((await refuse(options)) === null) await route.continue(options)
    },
    fulfill: async (options) => {
      if (options?.response !== undefined) rules.answeredByServer.add(request)
      await route.fulfill(options)
    },
  }
  return new Proxy(route, {
    get(target, name) {
      if (Object.hasOwn(overrides, name)) return overrides[name]
      const value = Reflect.get(target, name)
      return typeof value === 'function' ? value.bind(target) : value
    },
  })
}

/**
 * A WebSocket route for a handler the check added, whose `connectToServer`
 * obeys the guard: a blocked socket is closed and recorded, and the call throws.
 */
function checkedSocket(socket, rules) {
  const connectToServer = () => {
    const url = socket.url()
    const reason = blockReason(url, 'GET', rules.server, rules.policy)
    if (reason === null) return socket.connectToServer()
    rules.recordAbort(url, 'WEBSOCKET', reason)
    closeBlockedSocket(socket)
    throw new Error(`the guard refused connectToServer: ${quotableReason(reason, url)}`)
  }
  return new Proxy(socket, {
    get(target, name) {
      if (name === 'connectToServer') return connectToServer
      const value = Reflect.get(target, name)
      return typeof value === 'function' ? value.bind(target) : value
    },
  })
}

/**
 * Closes a socket the guard refused without awaiting it. The close rejects
 * when its page is already gone, and then the socket is gone with it, so that
 * rejection is dropped instead of ending the check as unhandled.
 */
function closeBlockedSocket(socket) {
  Promise.resolve(socket.close()).catch(() => {})
}

/** Whether two `url` arguments of `route` are the same, as Playwright compares them for `unroute`. */
function sameRouteUrl(left, right) {
  if (!(left instanceof RegExp) || !(right instanceof RegExp)) return left === right
  return left.source === right.source && left.flags === right.flags
}

/**
 * Makes every handler later added with `target.route` or
 * `target.routeWebSocket` (a context or a page) get a {@link checkedRoute} or
 * {@link checkedSocket}. Playwright runs the newest handler first, so a
 * check's handler always runs before the guard's. `unroute` and `unrouteAll`
 * remove only handlers added this way, never the guard's own.
 */
function guardLaterRoutes(target, rules) {
  if (rules.targets.has(target)) return
  rules.targets.add(target)
  const route = target.route.bind(target)
  const unroute = target.unroute.bind(target)
  const routeWebSocket = target.routeWebSocket.bind(target)
  let owned = []
  const removeOwned = async (removed) => {
    owned = owned.filter((entry) => !removed.includes(entry))
    for (const entry of removed) await unroute(entry.url, entry.wrapper)
  }
  target.route = (url, handler, options) => {
    const wrapper = (routed, request) => handler(checkedRoute(routed, rules), request)
    owned.push({ url, handler, wrapper })
    return route(url, wrapper, options)
  }
  target.unroute = (url, handler) => {
    const matches = (entry) => sameRouteUrl(entry.url, url) && (handler === undefined || entry.handler === handler)
    return removeOwned(owned.filter(matches))
  }
  // Playwright's own unrouteAll would also drop the guard's handler; removing
  // the check's handlers one by one leaves it, so `behavior` has nothing to wait for.
  target.unrouteAll = () => removeOwned(owned)
  target.routeWebSocket = (url, handler) => routeWebSocket(url, (socket) => handler(checkedSocket(socket, rules)))
}

/**
 * Installs the guard on a Playwright `BrowserContext` before any page opens.
 * Prefer {@link newGuardedContext}, which also blocks service workers.
 *
 * @param {import('playwright').BrowserContext} context a context with no pages yet
 * @param {{ serverUrl: string, allow?: string[], galleryId?: string | number, mockedWorks?: (string | number)[] }} options
 *   `serverUrl` is the address printed on the "tsuburu is running at" line.
 *   `allow` names what this check really tests: `content` (with `galleryId`,
 *   the id read at run time from the gitignored check file, which the guard
 *   reads too and compares), `search`, or names from {@link ACTIONS}.
 *   `mockedWorks` are fixture ids `openChecked` may open as `#/g/<id>`; every
 *   request naming one is aborted unless the check's own mock answers it.
 * @returns {Promise<{ aborted: object[], leaked: object[], settled: () => Promise<void> }>}
 *   live lists of blocked requests and of responses that arrived although the
 *   guard would block them (`mocked: true` when a route handler answered from
 *   a fixture, without a real response); a check awaits `settled()`, which
 *   finishes the `mocked` marking of every response that has arrived, and then
 *   asserts both. The check gallery id is masked in both. Handlers the check
 *   adds later with `route` or `routeWebSocket` on the context or a page
 *   cannot `fetch`, `continue` or connect a blocked request, and `unroute` or
 *   `unrouteAll` cannot remove the guard.
 * @throws {Error} if the context already has a page or was guarded before,
 *   Playwright has no `routeWebSocket`, `serverUrl` is not a loopback http(s)
 *   URL, `allow` names something unknown, or `galleryId` is not the id of a
 *   check file this process cannot write
 */
export async function guardContext(context, { serverUrl, allow = [], galleryId, mockedWorks = [] } = {}) {
  if (context.pages().length > 0) {
    throw new Error('guardContext must run before any page is opened in the context')
  }
  if (guarded.has(context)) throw new Error('this context is already guarded')
  if (typeof context.routeWebSocket !== 'function') {
    throw new Error('this Playwright has no routeWebSocket, so WebSockets cannot be guarded; use 1.48 or later')
  }
  const server = parseServer(serverUrl)
  const policy = makePolicy(allow, galleryId, mockedWorks)
  const mask = (text) => maskGalleryId(text, policy.galleryId)
  const aborted = []
  const leaked = []
  const addressReads = new Set()
  const recordAbort = (url, method, reason) => aborted.push({ url: mask(url), method, reason: mask(reason) })
  const rules = { server, policy, mask, recordAbort, answeredByServer: new WeakSet(), targets: new WeakSet() }

  await context.route('**/*', async (route) => {
    const request = route.request()
    const reason = blockReason(request.url(), request.method(), server, policy)
    if (reason !== null) {
      recordAbort(request.url(), request.method(), reason)
      await route.abort('blockedbyclient')
      return
    }
    if (!learnsImages(request.url(), server, policy)) {
      await route.fallback()
      return
    }
    // The check gallery's page and cover hashes are only known from its
    // details; reading them here, before the page sees the answer, is what
    // lets its images through and no other work's.
    let response
    let body
    try {
      response = await route.fetch()
      body = await response.text()
    } catch (error) {
      recordAbort(request.url(), request.method(), `detail fetch failed: ${errorText(error)}`)
      await route.abort('failed')
      return
    }
    for (const [, hash] of body.matchAll(IMAGE_PATH)) policy.imageHashes.add(hash)
    await route.fulfill({ response, body })
  })
  await context.routeWebSocket(/.*/, (socket) => {
    const reason = blockReason(socket.url(), 'GET', server, policy)
    if (reason === null) {
      socket.connectToServer()
      return
    }
    recordAbort(socket.url(), 'WEBSOCKET', reason)
    closeBlockedSocket(socket)
  })
  context.on('response', (response) => {
    const request = response.request()
    const url = request.url()
    if (url.startsWith('data:') || url.startsWith('blob:')) return undefined
    const reason = blockReason(url, request.method(), server, policy)
    if (reason === null) return undefined
    // Listed at once and as not mocked until proven, so a check that reads
    // the list while the server address is still being read errs on the safe side.
    const entry = {
      url: mask(url),
      method: request.method(),
      status: response.status(),
      reason: mask(reason),
      mocked: false,
    }
    leaked.push(entry)
    const reading = (async () => {
      try {
        // A response a route fulfilled has no server address. That proves only
        // that a handler answered, so a handler that took a real response
        // (checkedRoute marks those) does not count.
        entry.mocked = !rules.answeredByServer.has(request) && (await response.serverAddr()) === null
      } catch {
        entry.note = 'server address unreadable; counted as not mocked'
      }
    })()
    addressReads.add(reading)
    return reading.then(() => addressReads.delete(reading))
  })
  guardLaterRoutes(context, rules)
  context.on('page', (page) => guardLaterRoutes(page, rules))
  guarded.set(context, { server, policy, rules })
  const settled = async () => {
    while (addressReads.size > 0) await Promise.all([...addressReads])
  }
  return { aborted, leaked, settled }
}

/**
 * Creates a guarded context: `browser.newContext({ ...options, serviceWorkers:
 * 'block' })` with {@link guardContext} installed before any page exists.
 *
 * @param {import('playwright').Browser} browser
 * @param {{ serverUrl: string, allow?: string[], galleryId?: string | number, mockedWorks?: (string | number)[] } & object} options
 *   the guard's options; everything else goes to `browser.newContext`
 * @returns {Promise<{ context: import('playwright').BrowserContext, aborted: object[], leaked: object[], settled: () => Promise<void> }>}
 * @throws {Error} as {@link guardContext}; the context is closed first
 */
export async function newGuardedContext(browser, { serverUrl, allow, galleryId, mockedWorks, ...options } = {}) {
  const context = await browser.newContext({ ...options, serviceWorkers: 'block' })
  try {
    const lists = await guardContext(context, { serverUrl, allow, galleryId, mockedWorks })
    return { context, ...lists }
  } catch (error) {
    await context.close()
    throw error
  }
}

/**
 * The screens a policy lets a check open, as hash routes; the check gallery
 * appears as {@link CHECK_GALLERY_MARK}.
 *
 * @param {{ grants: Set<string>, galleryId: string | null, mockedWorks: Set<string> }} [policy]
 * @returns {string[]}
 */
export function openableScreens(policy = emptyPolicy()) {
  const screens = OPENABLE_HASH_ROUTES.map((path) => `#${path}`)
  if (policy.grants.has(SEARCH)) screens.push('#/')
  if (policy.galleryId !== null) screens.push(`#/g/${CHECK_GALLERY_MARK}`)
  if (policy.mockedWorks.size > 0) screens.push(`#/g/${MOCKED_WORK_MARK}`)
  return screens
}

/**
 * Whether a check may open this address. Without grants only
 * {@link OPENABLE_HASH_ROUTES}; `content` adds the check gallery's screen
 * (`#/g/<galleryId>`), `search` adds the search screen (`#/`), and each
 * mocked work adds its screen (`#/g/<id>`), whose requests stay blocked.
 *
 * @param {string} url
 * @param {{ grants: Set<string>, galleryId: string | null, mockedWorks: Set<string> }} [policy]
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
  if (policy.galleryId !== null && path === `/g/${policy.galleryId}`) return true
  const work = /^\/g\/(\d+)$/.exec(path)
  return work !== null && policy.mockedWorks.has(work[1])
}

/**
 * Opens a new page at `url` in a guarded context, refusing addresses that
 * show works the check did not allow. Error messages never repeat the
 * address's screen, so they carry no work id.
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
    throw new Error('openChecked refuses an address that is not a URL')
  }
  if (target.origin !== record.server.origin || target.pathname !== '/') {
    throw new Error(`openChecked refuses an address off the app: only ${record.server.origin}/ may be opened`)
  }
  if (!isOpenable(url, record.policy)) {
    const screens = openableScreens(record.policy).join(', ')
    throw new Error(`openChecked refuses this screen: only ${screens} may be opened`)
  }
  const page = await context.newPage()
  guardLaterRoutes(page, record.rules)
  try {
    await page.goto(url)
  } catch (error) {
    await page.close()
    // Playwright's message quotes the address, which can name a work.
    const kind = error instanceof Error && /^\w+$/.test(error.name) ? ` (${error.name})` : ''
    throw new Error(`openChecked could not open the screen${kind}`)
  }
  return page
}
