import assert from 'node:assert/strict'
import {
  chmodSync,
  closeSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, test } from 'node:test'
import { pathToFileURL } from 'node:url'

import {
  ACTIONS,
  CHECK_GALLERY_MARK,
  EXPECTED_SETTINGS_ABORTS,
  MOCKED_WORK_MARK,
  SERVER_ROUTES,
  blockReason,
  classify,
  expectedAborts,
  guardContext,
  isOpenable,
  maskGalleryId,
  newGuardedContext,
  openChecked,
  summarize,
  unexpectedAborts,
} from './guard.mjs'
import { canWrite } from './check-file-access.mjs'

const SERVER = 'http://127.0.0.1:41234/'
/** Stands in for the gitignored check gallery id; written into a temporary check file. */
const GALLERY = '700700700'
/** A fixture id, as a mocked work or a placeholder entry. */
const FIXTURE = '777000777'
/** Some other work, never the check gallery. */
const OTHER = '777000778'
const PAGE_HASH = 'a'.repeat(64)
const COVER_HASH = 'b'.repeat(64)
const OTHER_HASH = 'c'.repeat(64)

/**
 * A copy of guard.mjs beside a temporary `.agent-data/check-gallery.txt` that
 * holds `id`, so the content pass can be tested without the real check file.
 * With `writable`, the real probe sits beside the copy: the freshly written
 * check file is writable for its owner and for root, so the refusal runs the
 * real probe on the path the guard passes, whatever the uid. Otherwise a stub
 * answers read-only (root can write a mode-444 file), and throws for anything
 * but a `URL` of the check file, so a guard that probes the wrong file, or
 * passes a plain path, fails here. Contexts must be
 * guarded and opened with the same copy.
 */
const temporaryCheckouts = []
const READ_ONLY_PROBE = `export function canWrite(file) {
  if (!(file instanceof URL)) throw new Error('probed something that is not a URL: ' + file)
  if (!file.pathname.endsWith('/.agent-data/check-gallery.txt')) throw new Error('probed ' + file.pathname)
  return false
}
`
async function guardWithCheckFile(id = GALLERY, { writable = false } = {}) {
  const root = mkdtempSync(join(tmpdir(), 'tsuburu-guard-'))
  temporaryCheckouts.push(root)
  const tools = join(root, 'tools', 'ui-check')
  mkdirSync(tools, { recursive: true })
  mkdirSync(join(root, '.agent-data'))
  copyFileSync(new URL('./guard.mjs', import.meta.url), join(tools, 'guard.mjs'))
  if (writable) {
    copyFileSync(new URL('./check-file-access.mjs', import.meta.url), join(tools, 'check-file-access.mjs'))
  } else {
    writeFileSync(join(tools, 'check-file-access.mjs'), READ_ONLY_PROBE)
  }
  if (id !== null) writeFileSync(join(root, '.agent-data', 'check-gallery.txt'), `${id}\n`)
  return import(pathToFileURL(join(tools, 'guard.mjs')).href)
}
after(() => {
  for (const root of temporaryCheckouts) rmSync(root, { recursive: true, force: true })
})
const checked = await guardWithCheckFile()

/**
 * The `route`, `unroute`, `unrouteAll` and `routeWebSocket` a Playwright
 * context and page share; `unroute` matches as Playwright does.
 */
function fakeRoutes(target) {
  target.routes = []
  target.sockets = []
  target.route = async (pattern, handler) => target.routes.push({ pattern, handler })
  target.unroute = async (pattern, handler) => {
    target.routes = target.routes.filter((entry) => entry.pattern !== pattern || (handler && entry.handler !== handler))
  }
  target.unrouteAll = async () => {
    target.routes = []
  }
  target.routeWebSocket = async (pattern, handler) => target.sockets.push({ pattern, handler })
  return target
}

function fakePage(opened = []) {
  return fakeRoutes({ goto: async (url) => opened.push(url), close: async () => {} })
}

function fakeContext({ pages = [], webSockets = true } = {}) {
  const opened = []
  const listeners = {}
  const context = fakeRoutes({
    opened,
    listeners,
    closed: false,
    pages: () => pages,
    on: (event, handler) => {
      listeners[event] = handler
    },
    newPage: async () => fakePage(opened),
    close: async () => {
      context.closed = true
    },
  })
  if (!webSockets) delete context.routeWebSocket
  return context
}

function fakeRoute(url, method = 'GET', answer = '') {
  const outcome = { aborted: null, passed: false, fulfilled: null, fetched: false, continued: null }
  const fetch = async (options) => {
    if (answer instanceof Error) throw answer
    outcome.fetched = options ?? true
    return { text: async () => answer }
  }
  const request = { url: () => url, method: () => method }
  return {
    outcome,
    request: () => request,
    continue: async (options = {}) => {
      outcome.continued = options
    },
    abort: async (code) => {
      outcome.aborted = code
    },
    fallback: async (options) => {
      outcome.passed = options ?? true
    },
    fetch,
    fulfill: async (options) => {
      outcome.fulfilled = options
    },
  }
}

async function send(context, path, method = 'GET', answer = '') {
  const route = fakeRoute(new URL(path, SERVER).href, method, answer)
  await context.routes[0].handler(route)
  return route.outcome
}

const SERVER_ADDR = { ipAddress: '127.0.0.1', port: 41234 }

function fakeResponse(path, method = 'GET', { status = 200, serverAddr = SERVER_ADDR, request } = {}) {
  const url = new URL(path, SERVER).href
  const answered = request ?? { url: () => url, method: () => method }
  return {
    request: () => answered,
    status: () => status,
    serverAddr: async () => serverAddr,
  }
}

const ROUTER_SOURCE = readFileSync(new URL('../../crates/tsuburu-server/src/lib.rs', import.meta.url), 'utf8')

/**
 * The router chain of lib.rs, from `Router::new()` to `.with_state(`, with
 * comments blanked so a comment that names a handler call cannot stand in for
 * the call itself.
 */
function withoutComments(source) {
  return source.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, ' ')
}

function chainBounds(source) {
  const start = source.indexOf('Router::new()')
  const end = source.indexOf('.with_state(', start)
  assert.ok(start >= 0 && end > start, 'the router chain in lib.rs was not found')
  return { start, end }
}

function routerChain(source) {
  const { start, end } = chainBounds(source)
  return withoutComments(source.slice(start, end))
}

/** Calls that add routes or change what they do; the reader sees them only inside the chain. */
const ROUTER_CALL = /\.(?:route|layer|route_layer|fallback|fallback_service)\(|\bfallback_service\b/

/** lib.rs with the router chain cut out and comments blanked. */
function outsideChain(source) {
  const { start, end } = chainBounds(source)
  return withoutComments(source.slice(0, start)) + withoutComments(source.slice(end + '.with_state('.length))
}

/** Every method router axum offers, so one the table does not classify still shows up. */
const METHOD_CALL = /\b(get|post|put|delete|patch|head|options|trace|connect|any|on)\(/g
const HANDLER_CALL = /\b(get|post|put|delete|patch|head|options|trace|connect|any)\(\s*([A-Za-z_]\w*(?:::[A-Za-z_]\w*)+)\s*\)/g

/** Every `.route("path", handlers)` in the router, with the methods and `module::function` handlers it names. */
function routerTable(source = ROUTER_SOURCE) {
  const pieces = routerChain(source).split(/\.route\(\s*"/).slice(1)
  return pieces.map((piece) => {
    const path = piece.slice(0, piece.indexOf('"'))
    const calls = piece.split(/\.fallback\(/)[0]
    const methods = [...calls.matchAll(METHOD_CALL)].map(([, verb]) => verb.toUpperCase())
    for (const method of new Set(methods)) {
      const count = methods.filter((named) => named === method).length
      if (count > 1) throw new Error(`${method} named twice on ${path}`)
    }
    const handlers = Object.fromEntries(
      [...calls.matchAll(HANDLER_CALL)].map(([, verb, handler]) => [verb.toUpperCase(), handler]),
    )
    return { path, methods, handlers }
  })
}

/** The argument of every `.layer(` and `.route_layer(` in the router chain, with spaces collapsed. */
function routerLayers(source = ROUTER_SOURCE) {
  const chain = routerChain(source)
  const layers = []
  for (const found of chain.matchAll(/\.(?:route_)?layer\(/g)) {
    let depth = 1
    let at = found.index + found[0].length
    const from = at
    while (depth > 0 && at < chain.length) {
      if (chain[at] === '(') depth += 1
      if (chain[at] === ')') depth -= 1
      at += 1
    }
    const kind = found[0].startsWith('.route_') ? 'route_layer ' : ''
    layers.push(kind + chain.slice(from, at - 1).replace(/\s+/g, ' ').trim())
  }
  return layers
}

test('the router has no nested or merged routers the table could miss', () => {
  const source = readFileSync(new URL('../../crates/tsuburu-server/src/lib.rs', import.meta.url), 'utf8')
  assert.doesNotMatch(source, /\.(nest|nest_service|merge|route_service|fallback_service)\(/)
  assert.ok(routerTable().length > 50)
})

test('the binary adds no route, layer or router to the one lib.rs builds', () => {
  const main = readFileSync(new URL('../../crates/tsuburu/src/main.rs', import.meta.url), 'utf8')
  assert.doesNotMatch(withoutComments(main), /\.(?:route|layer|route_layer|merge|nest|nest_service)\(|\.fallback/)
})

test('lib.rs adds no route, layer or fallback outside the chain the reader reads', () => {
  assert.equal(ROUTER_SOURCE.split('Router::new()').length, 2, 'lib.rs must build exactly one router')
  assert.doesNotMatch(outsideChain(ROUTER_SOURCE), ROUTER_CALL)
  for (const [from, to] of [
    ['.with_state(state)', '.with_state(state)\n        .route("/api/extra", get(api::search))'],
    ['.with_state(state)', '.with_state(state)\n        .layer(axum::Extension(reach))'],
    ['.with_state(state)', '.with_state(state)\n        .route_layer(axum::Extension(reach))'],
    ['.with_state(state)', '.with_state(state)\n        .fallback(assets::serve)'],
    ['.with_state(state)', '.with_state(state)\n        .fallback_service(assets::serve)'],
    [
      'router_with_allowed_hosts(state, reach, guard::AllowedHosts::default())',
      'router_with_allowed_hosts(state, reach, guard::AllowedHosts::default()).layer(axum::Extension(reach))',
    ],
  ]) {
    assert.match(outsideChain(mutateRouter(from, to)), ROUTER_CALL, to)
  }
  assert.doesNotMatch(outsideChain(mutateRouter('.with_state(state)', '.with_state(state) // .layer(x)')), ROUTER_CALL)
})

/** The layers lib.rs adds today; a new one can change what a route does, so the table must be re-read. */
const KNOWN_LAYERS = [
  'axum::extract::DefaultBodyLimit::max(traces::IMPORT_BODY_LIMIT)',
  'axum::Extension(reach)',
  'axum::extract::DefaultBodyLimit::max(SHARD_UPLOAD_LIMIT)',
  'axum::middleware::from_fn_with_state(admission, guard::only_this_machine)',
  'axum::middleware::map_response(guard::forbid_framing)',
  'TraceLayer::new_for_http()',
]

function mutateRouter(from, to) {
  const mutated = ROUTER_SOURCE.replace(from, to)
  assert.notEqual(mutated, ROUTER_SOURCE, `mutation ${from} found nothing to change`)
  return mutated
}

test('the router reader ignores comments that name a handler', () => {
  const trailing = mutateRouter('get(update::state))', 'get(update::check)) // was get(update::state)')
  assert.deepEqual(routerTable(trailing).find(({ path }) => path === '/api/update').handlers, { GET: 'update::check' })
  const inside = mutateRouter('get(update::state))', 'get(/* get(update::state) */ update::check))')
  assert.deepEqual(routerTable(inside).find(({ path }) => path === '/api/update').handlers, { GET: 'update::check' })
})

test('the router reader refuses a method named twice on one route', () => {
  const twice = mutateRouter('get(update::state))', 'get(update::state).get(update::check))')
  assert.throws(() => routerTable(twice), /GET named twice on \/api\/update/)
})

test('the router reader sees every method router, not only the five it classifies', () => {
  for (const [call, method] of [
    ['head(update::check)', 'HEAD'],
    ['options(update::check)', 'OPTIONS'],
    ['any(update::check)', 'ANY'],
  ]) {
    const added = mutateRouter('get(update::state))', `get(update::state).${call})`)
    assert.deepEqual(routerTable(added).find(({ path }) => path === '/api/update').methods, ['GET', method])
  }
})

test('lib.rs adds only the layers the table was classified with', () => {
  assert.deepEqual(routerLayers(), KNOWN_LAYERS)
  const onRoute = mutateRouter('get(update::state))', 'get(update::state).layer(axum::Extension(reach)))')
  assert.notDeepEqual(routerLayers(onRoute), KNOWN_LAYERS)
  const routeLayer = mutateRouter(
    '.fallback(assets::serve)',
    '.route_layer(tower::util::MapRequestLayer::new(f))\n        .fallback(assets::serve)',
  )
  assert.notDeepEqual(routerLayers(routeLayer), KNOWN_LAYERS)
})

test('every route and method in lib.rs is classified', () => {
  const known = new Map(SERVER_ROUTES.map((route) => [route.path, route]))
  for (const { path, methods } of routerTable()) {
    const route = known.get(path)
    assert.ok(route, `route ${path} in lib.rs is missing from SERVER_ROUTES`)
    assert.ok(methods.length > 0, `no method read for ${path}`)
    for (const method of methods) {
      assert.ok(route.methods[method], `${method} ${path} in lib.rs is not classified`)
    }
    assert.deepEqual(Object.keys(route.methods).sort(), [...methods].sort(), `methods of ${path} differ`)
  }
})

test('every classified method names the handler lib.rs gives it', () => {
  const known = new Map(SERVER_ROUTES.map((route) => [route.path, route]))
  for (const { path, methods, handlers } of routerTable()) {
    const route = known.get(path)
    const plain = `a handler of ${path} is not a plain module::function`
    assert.deepEqual(Object.keys(handlers).sort(), [...methods].sort(), plain)
    assert.deepEqual(route.handlers, handlers, `handlers of ${path} changed; re-read them and re-classify the route`)
  }
  for (const route of SERVER_ROUTES) {
    if (route.shell) continue
    assert.deepEqual(Object.keys(route.handlers ?? {}).sort(), Object.keys(route.methods).sort(), route.path)
  }
})

test('the table names no route the router lacks', () => {
  const inRouter = new Set(routerTable().map(({ path }) => path))
  for (const route of SERVER_ROUTES) {
    if (route.shell) continue
    assert.ok(inRouter.has(route.path), `${route.path} is not in lib.rs`)
  }
})

test('every action named in the table is a known action', () => {
  const kinds = new Set(SERVER_ROUTES.flatMap((route) => Object.values(route.methods)))
  for (const kind of kinds) {
    assert.ok(['local', 'content', 'search'].includes(kind) || kind in ACTIONS, kind)
  }
  for (const name of Object.keys(ACTIONS)) assert.ok(kinds.has(name), `action ${name} guards no route`)
})

test('static segments win over parameters, as in axum', () => {
  assert.equal(classify('/api/artists/following', 'GET').kind, 'local')
  assert.equal(classify('/api/artists/someone', 'GET').kind, 'content')
  assert.equal(classify('/api/downloads/search', 'GET').kind, 'content')
  assert.equal(classify(`/api/downloads/${OTHER}`, 'GET').kind, 'local')
  assert.equal(classify('/api/dialogue/shards/hand-over', 'POST').kind, 'backup.handover')
  assert.equal(classify('/api/dialogue/shards/x.tsd', 'GET').kind, 'content')
})

test('installs one catch-all route, a websocket route and a response tripwire', async () => {
  const context = fakeContext()
  await guardContext(context, { serverUrl: SERVER })
  assert.equal(context.routes.length, 1)
  assert.equal(context.routes[0].pattern, '**/*')
  assert.equal(context.sockets.length, 1)
  assert.equal(typeof context.listeners.response, 'function')
})

test('refuses a context that already has a page, or is guarded twice', async () => {
  const opened = fakeContext({ pages: [{}] })
  await assert.rejects(guardContext(opened, { serverUrl: SERVER }), /before any page/)
  assert.equal(opened.routes.length, 0)
  const context = fakeContext()
  await guardContext(context, { serverUrl: SERVER })
  await assert.rejects(guardContext(context, { serverUrl: SERVER }), /already guarded/)
})

test('throws when Playwright cannot guard websockets', async () => {
  const context = fakeContext({ webSockets: false })
  await assert.rejects(guardContext(context, { serverUrl: SERVER }), /routeWebSocket/)
  assert.equal(context.routes.length, 0)
})

test('refuses a serverUrl without an http scheme', async () => {
  for (const serverUrl of ['localhost:41234', 'ftp://127.0.0.1/', 'not a url']) {
    await assert.rejects(guardContext(fakeContext(), { serverUrl }), (error) => {
      assert.match(error.message, /serverUrl/)
      assert.ok(!error.message.includes(serverUrl), serverUrl)
      return true
    })
  }
})

test('refuses a serverUrl that is not loopback, without quoting it', async () => {
  for (const serverUrl of [
    'http://example.com:8420/',
    'http://10.20.30.40:8420/',
    'https://192.168.1.2/',
    'http://127.example/',
    'http://localhost.example.com/',
    'http://127.0.0.1.example.com/',
    'http://127.0.0.1@example.com/',
    'http://0.0.0.0/',
    'http://[::2]/',
    'http://notlocalhost/',
    'http://example.localhost/',
  ]) {
    const context = fakeContext()
    await assert.rejects(guardContext(context, { serverUrl }), (error) => {
      assert.match(error.message, /serverUrl must be a loopback address/)
      assert.ok(!error.message.includes(new URL(serverUrl).hostname), serverUrl)
      return true
    })
    assert.equal(context.routes.length, 0)
  }
  for (const serverUrl of ['http://localhost:8420/', 'http://127.0.0.1:8420/', 'http://127.1.2.3/', 'http://[::1]:8420/']) {
    await guardContext(fakeContext(), { serverUrl })
  }
})

test('aborts every content, search and action route by default', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  const blocked = [
    ['/tn/abc.webp', 'GET'],
    ['/tn/wide/abc.webp', 'GET'],
    [`/img/abc.avif?id=${OTHER}`, 'GET'],
    [`/api/gallery/${OTHER}`, 'GET'],
    [`/api/cards?ids=${OTHER}`, 'GET'],
    ['/api/search?q=glasses', 'GET'],
    ['/api/words?q=gla', 'GET'],
    ['/api/artists/someone', 'GET'],
    ['/api/artists/someone', 'HEAD'],
    ['/api/series/something', 'GET'],
    [`/api/downloads/${OTHER}`, 'POST'],
    ['/api/downloads/search?q=x', 'GET'],
    ['/api/dialogue/enqueue', 'POST'],
    ['/api/dialogue/hunt', 'POST'],
    ['/api/dialogue/settings', 'PUT'],
    ['/api/dialogue/status', 'GET'],
    ['/api/dialogue/search?q=x', 'GET'],
    ['/api/dialogue/phrase?q=x', 'GET'],
    ['/api/update/check', 'POST'],
    ['/api/update/apply', 'POST'],
    ['/api/model/enable', 'POST'],
    ['/api/dialogue/corpus', 'POST'],
    ['/api/handoff?name=x', 'POST'],
    ['/api/dialogue/shards/hand-over', 'POST'],
    ['/api/traces/import', 'POST'],
    ['/api/dialogue/import?name=x', 'POST'],
    ['/api/dialogue/import-artifact', 'POST'],
    ['/api/dialogue/pack', 'PUT'],
    ['/api/quit', 'POST'],
  ]
  for (const [path, method] of blocked) {
    const outcome = await send(context, path, method)
    assert.equal(outcome.aborted, 'blockedbyclient', `${method} ${path}`)
    assert.equal(outcome.passed, false, `${method} ${path}`)
  }
  assert.equal(aborted.length, blocked.length)
  assert.equal(aborted[0].url, new URL('/tn/abc.webp', SERVER).href)
  assert.equal(aborted[0].reason, 'content: /tn/{file}')
  assert.equal(aborted.find((entry) => entry.url.endsWith('/api/quit')).reason, 'action quit: /api/quit')
  assert.equal(aborted.find((entry) => entry.url.endsWith('/api/dialogue/pack')).reason, 'content: /api/dialogue/pack')
  const corpusImport = aborted.find((entry) => entry.url.endsWith('/api/dialogue/import-artifact'))
  assert.equal(corpusImport.reason, 'action corpus.import: /api/dialogue/import-artifact')
})

test('passes the app shell and local routes', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  const allowed = [
    ['/', 'GET'],
    ['/', 'HEAD'],
    ['/assets/index-abc.js', 'GET'],
    ['/api/history', 'GET'],
    ['/api/favorites', 'GET'],
    ['/api/artists/following', 'GET'],
    ['/api/artists/someone/follow', 'PUT'],
    [`/api/downloads/${OTHER}`, 'GET'],
    [`/api/downloads/${OTHER}`, 'DELETE'],
    ['/api/downloads', 'GET'],
    ['/api/dialogue/corpus', 'GET'],
    ['/api/dialogue/pack', 'GET'],
    ['/api/dialogue/stored?limit=20', 'GET'],
    ['/api/dialogue/old-shards', 'GET'],
    ['/api/dialogue/old-shards/remove', 'POST'],
    ['/api/update', 'GET'],
    ['/api/quit', 'GET'],
    ['/api/model/disable', 'POST'],
  ]
  for (const [path, method] of allowed) {
    const outcome = await send(context, path, method)
    assert.equal(outcome.passed, true, `${method} ${path}`)
    assert.equal(outcome.aborted, null, `${method} ${path}`)
  }
  assert.deepEqual(aborted, [])
})

test('fails closed on paths and methods the table does not know', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  for (const [path, method] of [
    ['/api/new-thing', 'GET'],
    ['/api/history/', 'GET'],
    ['/other.html', 'GET'],
    ['/api/history', 'POST'],
    [`/api/favorites/${OTHER}`, 'GET'],
  ]) {
    const outcome = await send(context, path, method)
    assert.equal(outcome.aborted, 'blockedbyclient', `${method} ${path}`)
  }
  assert.match(aborted[0].reason, /^unclassified path/)
  assert.match(aborted[3].reason, /^unclassified method POST/)
})

/** Runs the guard's own handler on a raw URL, which `new URL(path, SERVER)` could rewrite. */
async function sendUrl(context, url, method = 'GET') {
  const route = fakeRoute(url, method)
  await context.routes[0].handler(route)
  return route.outcome
}

test('classifies by path alone: query, fragment, encoded and doubled slashes, dots and trailing slashes', async () => {
  const context = fakeContext()
  const { aborted } = await checked.guardContext(context, { serverUrl: SERVER, allow: ['content'], galleryId: GALLERY })
  const origin = SERVER.slice(0, -1)
  const cases = [
    ['/api/dialogue/status?x=1', 'content: /api/dialogue/status'],
    ['/api/dialogue/status?/api/history', 'content: /api/dialogue/status'],
    ['/api/dialogue/status#/api/history', 'content: /api/dialogue/status'],
    ['/api/dialogue/status/', 'unclassified path'],
    ['/api/dialogue/status/?x=1', 'unclassified path'],
    ['/api/dialogue%2Fstatus', 'unclassified path'],
    ['/api%2fdialogue%2fstatus', 'unclassified path'],
    ['/api/history%2F..%2Fdialogue%2Fstatus', 'unclassified path'],
    ['/api/history%3F', 'unclassified path'],
    ['/api/dialogue/status%2e', 'unclassified path'],
    ['//api/dialogue/status', 'unclassified path'],
    ['/api//dialogue/status', 'unclassified path'],
    [`/api/gallery//${GALLERY}`, 'unclassified path'],
    [`/api/gallery/${GALLERY}/`, 'unclassified path'],
    [`/api/gallery/${GALLERY}%2F`, 'content: /api/gallery/{id}'],
    [`/api/gallery/${GALLERY}%2f..%2f${OTHER}`, 'content: /api/gallery/{id}'],
    [`/api/gallery/%3${GALLERY.slice(0, 1)}${GALLERY.slice(1)}`, 'content: /api/gallery/{id}'],
    // The browser and the server resolve encoded dot segments, so these are the routes they name.
    [`/api/history/%2e%2e/gallery/${OTHER}`, 'content: /api/gallery/{id}'],
    ['/assets/%2E%2E/api/dialogue/status', 'content: /api/dialogue/status'],
    ['/api/history/.%2e/dialogue/status?x', 'content: /api/dialogue/status'],
  ]
  for (const [path, reason] of cases) {
    const outcome = await sendUrl(context, `${origin}${path}`)
    assert.equal(outcome.aborted, 'blockedbyclient', path)
    assert.equal(outcome.passed, false, path)
    assert.equal(summarize([aborted.at(-1)])[0].reason, reason, path)
  }
  assert.equal(aborted.length, cases.length)
  assert.equal((await sendUrl(context, `${origin}/api/gallery/${GALLERY}?x=1#y`)).fulfilled.body, '')
  assert.equal((await sendUrl(context, `${origin}/api/history?x=/tn/a.webp#/api/quit`)).passed, true)
})

test('a mocked work opens its screen but every request naming it is aborted unless the check mocks it', async () => {
  const context = fakeContext()
  const { aborted, leaked } = await guardContext(context, { serverUrl: SERVER, mockedWorks: [FIXTURE] })
  const page = await openChecked(context, `${SERVER}#/g/${FIXTURE}?p=0`)
  await assert.rejects(openChecked(context, `${SERVER}#/g/${OTHER}`), (error) => {
    assert.ok(error.message.includes(`#/g/${MOCKED_WORK_MARK}`), error.message)
    assert.doesNotMatch(error.message, new RegExp(`${OTHER}|${FIXTURE}`))
    return true
  })
  const encoded = [...FIXTURE].map((digit) => `%3${digit}`).join('')
  const unmocked = [
    [`/api/gallery/${FIXTURE}`, 'GET', '/api/gallery/{id}'],
    [`/api/gallery/${FIXTURE}?lang=ja`, 'GET', '/api/gallery/{id}'],
    [`/api/cards?ids=${FIXTURE}`, 'GET', '/api/cards'],
    [`/api/cards?ids=${OTHER},${FIXTURE}`, 'GET', '/api/cards'],
    [`/api/keywords/${FIXTURE}`, 'GET', '/api/keywords/{id}'],
    [`/api/keywords/${FIXTURE}/near`, 'GET', '/api/keywords/{id}/near'],
    [`/api/downloads/${FIXTURE}`, 'GET', '/api/downloads/{id}'],
    [`/api/downloads/${encoded}`, 'DELETE', '/api/downloads/{id}'],
    [`/api/history/${FIXTURE}`, 'PUT', '/api/history/{id}'],
    [`/api/favorites/${FIXTURE}`, 'PUT', '/api/favorites/{id}'],
    [`/api/favorites?near=${FIXTURE}`, 'GET', '/api/favorites'],
  ]
  for (const [path, method] of unmocked) {
    assert.equal((await send(context, path, method)).aborted, 'blockedbyclient', `${method} ${path}`)
  }
  assert.deepEqual(
    unexpectedAborts(aborted).map((entry) => [entry.method, entry.reason]),
    unmocked.map(([, method, pattern]) => [method, `mocked work: ${pattern}`]),
  )
  assert.equal((await send(context, `/api/downloads/${OTHER}`)).passed, true)
  assert.equal((await send(context, `/api/favorites/1${FIXTURE}`, 'PUT')).passed, true)

  const answer = JSON.stringify({ id: Number(FIXTURE), title: 'placeholder' })
  await page.route('**/api/gallery/**', (route) => route.fulfill({ body: answer }))
  const mocked = await sendToCheck(page, `/api/gallery/${FIXTURE}`)
  await mocked.done
  assert.equal(mocked.route.outcome.fulfilled.body, answer)
  await page.route('**/api/keywords/**', (route) => route.fallback())
  const missed = await sendToCheck(page, `/api/keywords/${FIXTURE}`)
  await missed.done
  assert.equal(missed.route.outcome.passed, true, 'fallback reaches the guard, which aborts it as above')
  await page.route('**/api/cards**', (route) => route.continue())
  const forwarded = await sendToCheck(page, `/api/cards?ids=${FIXTURE}`)
  await forwarded.done
  assert.equal(forwarded.route.outcome.continued, null)
  assert.equal(aborted.at(-1).reason, 'mocked work: /api/cards')
  await context.listeners.response(fakeResponse(`/api/gallery/${FIXTURE}`, 'GET', { serverAddr: null }))
  assert.deepEqual(summarize(leaked), [
    { method: 'GET', reason: 'mocked work: /api/gallery/{id}', mocked: true, count: 1 },
  ])
})

test('a mocked work never gets the content pass, and the check gallery keeps it', async () => {
  const context = fakeContext()
  const { aborted } = await checked.guardContext(context, {
    serverUrl: SERVER,
    allow: ['content'],
    galleryId: GALLERY,
    mockedWorks: [FIXTURE],
  })
  assert.equal((await send(context, `/api/keywords/${GALLERY}`)).passed, true)
  assert.equal((await send(context, `/api/keywords/${FIXTURE}`)).aborted, 'blockedbyclient')
  assert.equal((await send(context, `/api/cards?ids=${GALLERY},${FIXTURE}`)).aborted, 'blockedbyclient')
  assert.deepEqual(
    aborted.map((entry) => entry.reason),
    ['mocked work: /api/keywords/{id}', 'mocked work: /api/cards'],
  )
  for (const mockedWorks of [`${FIXTURE}`, [`${FIXTURE}/../1`], ['x']]) {
    await assert.rejects(guardContext(fakeContext(), { serverUrl: SERVER, mockedWorks }), (error) => {
      assert.match(error.message, /mockedWorks/)
      assert.doesNotMatch(error.message, new RegExp(FIXTURE))
      return true
    })
  }
})

test('aborts every host but the local server', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  for (const url of [
    'https://example.com/tn/abc.webp',
    'http://127.0.0.1:9999/',
    'http://localhost:41234/',
    'https://fonts.example.net/font.woff2',
  ]) {
    const route = fakeRoute(url)
    await context.routes[0].handler(route)
    assert.equal(route.outcome.aborted, 'blockedbyclient', url)
  }
  assert.equal(aborted.length, 4)
  assert.match(aborted[0].reason, /^foreign host/)
})

test('closes websockets to other hosts and connects local ones', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  const handler = context.sockets[0].handler
  const events = []
  const socket = (url) => ({
    url: () => url,
    close: () => events.push(['close', url]),
    connectToServer: () => events.push(['connect', url]),
  })
  handler(socket('wss://example.com/live'))
  handler(socket('ws://127.0.0.1:41234/'))
  assert.deepEqual(events, [
    ['close', 'wss://example.com/live'],
    ['connect', 'ws://127.0.0.1:41234/'],
  ])
  assert.equal(aborted.length, 1)
})

test('allow opens only the named action and rejects unknown names', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER, allow: ['update.apply'] })
  assert.equal((await send(context, '/api/update/apply', 'POST')).passed, true)
  assert.equal((await send(context, '/api/update/check', 'POST')).aborted, 'blockedbyclient')
  assert.equal(aborted.length, 1)
  const backup = fakeContext()
  await guardContext(backup, { serverUrl: SERVER, allow: ['backup.import'] })
  assert.equal((await send(backup, '/api/traces/import', 'POST')).passed, true)
  assert.equal((await send(backup, '/api/dialogue/import?name=x', 'POST')).passed, true)
  assert.equal((await send(backup, '/api/dialogue/import-artifact', 'POST')).aborted, 'blockedbyclient')
  await assert.rejects(guardContext(fakeContext(), { serverUrl: SERVER, allow: ['update'] }), /unknown allow name/)
  await assert.rejects(guardContext(fakeContext(), { serverUrl: SERVER, allow: ['update.apply', FIXTURE] }), (error) => {
    assert.match(error.message, /unknown allow name at position 2/)
    assert.ok(!error.message.includes(FIXTURE))
    return true
  })
  await assert.rejects(guardContext(fakeContext(), { serverUrl: SERVER, allow: 'quit' }), /array/)
})

test('refuses a check file this process can write, without quoting it', async () => {
  const writable = await guardWithCheckFile(GALLERY, { writable: true })
  const context = fakeContext()
  await assert.rejects(
    writable.guardContext(context, { serverUrl: SERVER, allow: ['content'], galleryId: GALLERY }),
    (error) => {
      assert.match(error.message, /check-gallery\.txt is writable by this process/)
      assert.match(error.message, /chmod 444 \.agent-data\/check-gallery\.txt/)
      assert.match(error.message, /check-gallery\.txt:ro/)
      assert.match(error.message, /send that one file from the Mac checkout into the job folder/)
      assert.doesNotMatch(error.message, new RegExp(GALLERY))
      return true
    },
  )
  assert.equal(context.routes.length, 0)
  // The same id in a read-only file gets the pass.
  await checked.guardContext(fakeContext(), { serverUrl: SERVER, allow: ['content'], galleryId: GALLERY })
  // Without the content pass the file is never read, so a writable one does not matter.
  await writable.guardContext(fakeContext(), { serverUrl: SERVER })
})

test('the read-only stub answers only for the URL the guard passes', async () => {
  const root = mkdtempSync(join(tmpdir(), 'tsuburu-stub-'))
  temporaryCheckouts.push(root)
  const stub = join(root, 'check-file-access.mjs')
  writeFileSync(stub, READ_ONLY_PROBE)
  const { canWrite: stubCanWrite } = await import(pathToFileURL(stub).href)
  const file = join(root, '.agent-data', 'check-gallery.txt')
  assert.equal(stubCanWrite(pathToFileURL(file)), false)
  // A plain path works in a temporary folder but not in a checkout whose path
  // needs percent-encoding, so the stub refuses it rather than hide that edit.
  assert.throws(() => stubCanWrite(file), /not a URL/)
  assert.throws(() => stubCanWrite(pathToFileURL(file).pathname), /not a URL/)
  assert.throws(() => stubCanWrite(pathToFileURL(join(root, 'check-gallery.txt'))), /probed/)
})

test('the real writability probe answers what this process can do', () => {
  const root = mkdtempSync(join(tmpdir(), 'tsuburu-access-'))
  temporaryCheckouts.push(root)
  const file = join(root, 'check-gallery.txt')
  writeFileSync(file, `${GALLERY}\n`)
  assert.equal(canWrite(file), true)
  assert.equal(canWrite(pathToFileURL(file)), true)
  chmodSync(file, 0o444)
  // Root with its default capabilities can still rewrite a file without write
  // bits, and root without them cannot, so the answer is compared with the act.
  let opened = true
  try {
    closeSync(openSync(file, 'r+'))
  } catch {
    opened = false
  }
  assert.equal(canWrite(file), opened)
  assert.equal(canWrite(pathToFileURL(file)), opened)
  assert.throws(() => canWrite(join(root, 'missing.txt')), (error) => {
    assert.match(error.message, /cannot tell whether .* is read-only \(ENOENT\)/)
    assert.ok(!error.message.includes(root))
    return true
  })
})

test('content needs a gallery id, and a gallery id needs content', async () => {
  const { guardContext } = checked
  await assert.rejects(guardContext(fakeContext(), { serverUrl: SERVER, allow: ['content'] }), /galleryId/)
  await assert.rejects(guardContext(fakeContext(), { serverUrl: SERVER, galleryId: GALLERY }), /galleryId/)
  await assert.rejects(
    guardContext(fakeContext(), { serverUrl: SERVER, allow: ['content'], galleryId: `${GALLERY}/../3` }),
    /work number/,
  )
})

test('only the id in the check file gets the content pass', async () => {
  const content = (id) => ({ serverUrl: SERVER, allow: ['content'], galleryId: id })
  await assert.rejects(checked.guardContext(fakeContext(), content(FIXTURE)), (error) => {
    assert.match(error.message, /not the id in \.agent-data\/check-gallery\.txt/)
    assert.doesNotMatch(error.message, new RegExp(`${FIXTURE}|${GALLERY}`))
    return true
  })
  await checked.guardContext(fakeContext(), content(` ${GALLERY} `))
  // This module sits beside this checkout's own check file, whatever it holds;
  // a fixture id never matches it.
  await assert.rejects(guardContext(fakeContext(), content(FIXTURE)), /check-gallery\.txt/)
  const missing = await guardWithCheckFile(null)
  await assert.rejects(missing.guardContext(fakeContext(), content(GALLERY)), (error) => {
    assert.match(error.message, /needs \.agent-data\/check-gallery\.txt/)
    assert.match(error.message, /chmod 444 \.agent-data\/check-gallery\.txt/)
    assert.match(error.message, /check-gallery\.txt:ro/)
    assert.match(error.message, /send that one file from the Mac checkout into the job folder/)
    return true
  })
  const garbled = await guardWithCheckFile('not a number')
  await assert.rejects(garbled.guardContext(fakeContext(), content(GALLERY)), /does not hold one work number/)
  await assert.rejects(
    checked.guardContext(fakeContext(), { ...content(GALLERY), mockedWorks: [GALLERY] }),
    /cannot also be a mocked work/,
  )
})

test('content opens only the check gallery and the images its details name', async () => {
  const context = fakeContext()
  const { aborted } = await checked.guardContext(context, {
    serverUrl: SERVER,
    allow: ['content'],
    galleryId: GALLERY,
  })
  assert.equal((await send(context, `/tn/${PAGE_HASH}.avif`)).aborted, 'blockedbyclient')

  const details = JSON.stringify({ id: Number(GALLERY), pages: [{ src: `/img/${PAGE_HASH}.avif` }] })
  const gallery = await send(context, `/api/gallery/${GALLERY}?lang=en`, 'GET', details)
  assert.equal(gallery.fulfilled.body, details)
  const card = JSON.stringify([{ id: Number(GALLERY), thumbnail: `/tn/wide/${COVER_HASH}.avif` }])
  assert.equal((await send(context, `/api/cards?ids=${GALLERY}`, 'GET', card)).fulfilled.body, card)

  for (const path of [`/img/${PAGE_HASH}.avif`, `/tn/${PAGE_HASH}.avif`, `/tn/wide/${COVER_HASH}.avif`]) {
    assert.equal((await send(context, path)).passed, true, path)
  }
  assert.equal((await send(context, `/api/downloads/${GALLERY}`, 'POST')).passed, true)
  assert.equal((await send(context, `/api/keywords/${GALLERY}`)).passed, true)

  for (const [path, method] of [
    [`/img/${OTHER_HASH}.avif`, 'GET'],
    [`/api/gallery/${OTHER}`, 'GET'],
    [`/api/gallery/0${GALLERY}`, 'GET'],
    [`/api/cards?ids=${GALLERY},${OTHER}`, 'GET'],
    [`/api/cards?ids=${GALLERY}&ids=${OTHER}`, 'GET'],
    [`/api/cards?ids=${GALLERY}&ids=${GALLERY}`, 'GET'],
    [`/api/downloads/${OTHER}`, 'POST'],
    [`/api/keywords/${GALLERY}/near`, 'GET'],
    ['/api/search?q=glasses', 'GET'],
  ]) {
    assert.equal((await send(context, path, method)).aborted, 'blockedbyclient', `${method} ${path}`)
  }
  assert.equal(aborted.length, 10)
})

test('a failed detail fetch is aborted and recorded, not left hanging', async () => {
  const context = fakeContext()
  const { aborted } = await checked.guardContext(context, {
    serverUrl: SERVER,
    allow: ['content'],
    galleryId: GALLERY,
  })
  const outcome = await send(context, `/api/gallery/${GALLERY}`, 'GET', new Error('Timeout 30000ms exceeded'))
  assert.equal(outcome.aborted, 'failed')
  assert.equal(outcome.fulfilled, null)
  assert.equal(aborted.length, 1)
  assert.equal(aborted[0].reason, 'detail fetch failed: Timeout 30000ms exceeded')
})

test('the check gallery id is masked in every recorded entry and error', async () => {
  const context = fakeContext()
  const { aborted, leaked } = await checked.guardContext(context, {
    serverUrl: SERVER,
    allow: ['content'],
    galleryId: GALLERY,
  })
  await send(context, `/api/keywords/${GALLERY}/near`)
  await send(context, `/api/gallery/${GALLERY}/`)
  await send(context, `/api/gallery/${GALLERY}`, 'GET', new Error(`failed for /api/gallery/${GALLERY}`))
  await send(context, `/api/gallery/1${GALLERY}`)
  await context.listeners.response(fakeResponse(`/api/keywords/${GALLERY}/near`))
  const evidence = JSON.stringify({ aborted, leaked })
  assert.doesNotMatch(evidence, new RegExp(`(?<!\\d)${GALLERY}(?!\\d)`))
  assert.equal(aborted[0].url, `${SERVER}api/keywords/${CHECK_GALLERY_MARK}/near`)
  assert.match(aborted[1].reason, new RegExp(`^unclassified path /api/gallery/${CHECK_GALLERY_MARK}/$`))
  assert.match(aborted[2].reason, new RegExp(`${CHECK_GALLERY_MARK}$`))
  assert.ok(aborted[3].url.endsWith(`/api/gallery/1${GALLERY}`))
  assert.match(leaked[0].url, new RegExp(CHECK_GALLERY_MARK))

  await assert.rejects(checked.openChecked(context, `${SERVER}#/g/${OTHER}`), (error) => {
    assert.doesNotMatch(error.message, new RegExp(`${OTHER}|${GALLERY}`))
    assert.match(error.message, new RegExp(`#/g/${CHECK_GALLERY_MARK}`))
    return true
  })
  await assert.rejects(
    checked.guardContext(fakeContext(), { serverUrl: SERVER, allow: ['content'], galleryId: `${GALLERY}/../7` }),
    (error) => !new RegExp(`${GALLERY}|/7`).test(error.message),
  )
  assert.equal(maskGalleryId(`a ${GALLERY} b`, null), `a ${GALLERY} b`)
})

test('search opens only the search routes', async () => {
  const context = fakeContext()
  await guardContext(context, { serverUrl: SERVER, allow: ['search'] })
  assert.equal((await send(context, '/api/search?q=glasses')).passed, true)
  assert.equal((await send(context, '/api/words?q=gla')).passed, true)
  assert.equal((await send(context, `/api/cards?ids=${OTHER},${FIXTURE}`)).aborted, 'blockedbyclient')
  assert.equal((await send(context, '/api/downloads/search?q=x')).aborted, 'blockedbyclient')
})

test('the tripwire records responses the guard would have blocked', async () => {
  const context = fakeContext()
  const { leaked } = await guardContext(context, { serverUrl: SERVER })
  await context.listeners.response(fakeResponse('/api/history'))
  await context.listeners.response(fakeResponse('/tn/abc.webp'))
  await context.listeners.response({ request: () => ({ url: () => 'data:image/png;base64,AA', method: () => 'GET' }) })
  assert.equal(leaked.length, 1)
  assert.equal(leaked[0].reason, 'content: /tn/{file}')
  assert.equal(leaked[0].status, 200)
  assert.equal(leaked[0].mocked, false)
})

test('the tripwire marks answers a route fulfilled as mocked', async () => {
  const context = fakeContext()
  const { leaked } = await guardContext(context, { serverUrl: SERVER })
  await context.listeners.response(fakeResponse('/api/dialogue/status', 'GET', { serverAddr: null }))
  const unreadable = fakeResponse('/tn/abc.webp')
  unreadable.serverAddr = async () => {
    throw new Error('Target page, context or browser has been closed')
  }
  await context.listeners.response(unreadable)
  assert.equal(leaked.length, 2)
  assert.equal(leaked[0].mocked, true)
  assert.equal(leaked[1].mocked, false)
  assert.match(leaked[1].note, /server address unreadable/)
  assert.deepEqual(
    leaked.filter((entry) => !entry.mocked).map((entry) => entry.reason),
    ['content: /tn/{file}'],
  )
})

/** Runs the handler a check added to `target` (newest first, as Playwright does) on a request for `path`. */
async function sendToCheck(target, path, method = 'GET') {
  const route = fakeRoute(new URL(path, SERVER).href, method)
  const { handler } = target.routes.at(-1)
  return { route, done: handler(route, route.request()) }
}

test('a check route cannot fetch or continue a request the guard blocks', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  await context.route('**/api/dialogue/status', async (route) => {
    const response = await route.fetch()
    await route.fulfill({ response, json: {} })
  })
  const status = await sendToCheck(context, '/api/dialogue/status')
  await assert.rejects(status.done, /refused route\.fetch: content: \/api\/dialogue\/status/)
  assert.equal(status.route.outcome.fetched, false)
  assert.equal(status.route.outcome.aborted, 'blockedbyclient')
  assert.equal(status.route.outcome.fulfilled, null)

  await context.route('**/tn/**', (route) => route.continue())
  const cover = await sendToCheck(context, '/tn/abc.webp')
  await cover.done
  assert.equal(cover.route.outcome.continued, null)
  assert.equal(cover.route.outcome.aborted, 'blockedbyclient')

  await context.route('**/api/history', (route) => route.continue({ url: `${SERVER}tn/abc.webp` }))
  const redirected = await sendToCheck(context, '/api/history')
  await redirected.done
  assert.equal(redirected.route.outcome.continued, null)

  await context.route('**/api/update', async (route) => route.fulfill({ response: await route.fetch() }))
  const update = await sendToCheck(context, '/api/update')
  await update.done
  assert.equal(update.route.outcome.fetched, true)
  assert.notEqual(update.route.outcome.fulfilled, null)
  assert.deepEqual(
    aborted.map((entry) => entry.reason),
    ['content: /api/dialogue/status', 'content: /tn/{file}', 'content: /tn/{file}'],
  )
})

test('an answer a check handler took from a real response is not counted as mocked', async () => {
  const context = fakeContext()
  const { leaked } = await guardContext(context, { serverUrl: SERVER })
  const fromServer = { status: () => 200 }
  await context.route('**/api/dialogue/status', (route) => route.fulfill({ response: fromServer }))
  const status = await sendToCheck(context, '/api/dialogue/status')
  await status.done
  await context.route('**/tn/**', (route) => route.fulfill({ body: '' }))
  const cover = await sendToCheck(context, '/tn/abc.webp')
  await cover.done
  for (const { route } of [status, cover]) {
    const request = route.request()
    await context.listeners.response(fakeResponse('/', 'GET', { serverAddr: null, request }))
  }
  assert.deepEqual(
    leaked.map((entry) => [entry.reason, entry.mocked]),
    [
      ['content: /api/dialogue/status', false],
      ['content: /tn/{file}', true],
    ],
  )
})

test('check routes on every page are guarded, and unroute still removes them', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  const popup = fakePage()
  context.listeners.page(popup)
  await popup.route('**/tn/**', (route) => route.continue())
  await (await sendToCheck(popup, '/tn/abc.webp')).done
  const page = await openChecked(context, `${SERVER}#/settings`)
  await page.route('**/img/**', (route) => route.continue())
  await (await sendToCheck(page, '/img/abc.avif')).done
  assert.deepEqual(
    aborted.map((entry) => entry.reason),
    ['content: /tn/{file}', 'content: /img/{file}'],
  )
  const handler = (route) => route.continue()
  await context.route('**/api/history', handler)
  assert.equal(context.routes.length, 2)
  await context.unroute('**/api/history', handler)
  assert.equal(context.routes.length, 1)
})

test('a check route cannot reach a blocked route by overriding fetch, and fallback reaches the guard', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  await context.route('**/api/history', (route) => route.fetch({ url: `${SERVER}api/gallery/${OTHER}/` }))
  const byUrl = await sendToCheck(context, '/api/history')
  await assert.rejects(byUrl.done, (error) => {
    assert.equal(error.message, 'the guard refused route.fetch: unclassified path')
    return true
  })
  assert.equal(byUrl.route.outcome.fetched, false)
  assert.equal(byUrl.route.outcome.aborted, 'blockedbyclient')

  await context.route('**/api/quit', (route) => route.fetch({ method: 'POST' }))
  const byMethod = await sendToCheck(context, '/api/quit')
  await assert.rejects(byMethod.done, /refused route\.fetch: action quit: \/api\/quit/)
  assert.equal(byMethod.route.outcome.fetched, false)
  await context.route('**/api/update', (route) => route.continue({ method: 'POST', url: `${SERVER}api/update/apply` }))
  const continued = await sendToCheck(context, '/api/update')
  await continued.done
  assert.equal(continued.route.outcome.continued, null)

  await context.route('**/api/favorites', async (route) => {
    try {
      await route.fetch({ url: `${SERVER}tn/abc.webp` })
    } catch {
      // A check that swallows the refusal still leaves the request aborted.
    }
  })
  const swallowed = await sendToCheck(context, '/api/favorites')
  await swallowed.done
  assert.equal(swallowed.route.outcome.aborted, 'blockedbyclient')
  assert.equal(swallowed.route.outcome.fetched, false)

  await context.route('**/api/downloads', (route) => route.fallback({ url: `${SERVER}tn/abc.webp` }))
  const fellBack = await sendToCheck(context, '/api/downloads')
  await fellBack.done
  assert.deepEqual(fellBack.route.outcome.passed, { url: `${SERVER}tn/abc.webp` })
  assert.equal(fellBack.route.outcome.aborted, null, 'the guard handler decides on the overridden request next')
  assert.deepEqual(
    aborted.map((entry) => [entry.method, entry.reason]),
    [
      ['GET', `unclassified path /api/gallery/${OTHER}/`],
      ['POST', 'action quit: /api/quit'],
      ['POST', 'action update.apply: /api/update/apply'],
      ['GET', 'content: /tn/{file}'],
    ],
  )
})

test('unroute and unrouteAll remove only the check handlers, never the guard', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  const guardHandler = context.routes[0].handler
  const fixture = (route) => route.fulfill({ body: '' })
  for (const pattern of ['**/*', '**/*', /.*/, '**/api/history']) await context.route(pattern, fixture)
  assert.equal(context.routes.length, 5)
  await context.unroute('**/*')
  assert.deepEqual(context.routes.map(({ pattern }) => String(pattern)), ['**/*', '/.*/', '**/api/history'])
  assert.equal(context.routes[0].handler, guardHandler)
  await context.unroute(/.*/)
  await context.unroute('**/api/history', () => {})
  assert.equal(context.routes.length, 2)
  await context.unrouteAll({ behavior: 'ignoreErrors' })
  assert.deepEqual(context.routes, [{ pattern: '**/*', handler: guardHandler }])
  assert.equal((await send(context, '/tn/abc.webp')).aborted, 'blockedbyclient')

  const page = await openChecked(context, `${SERVER}#/settings`)
  await page.route('**/*', fixture)
  await page.unrouteAll()
  await page.unroute('**/*')
  assert.deepEqual(page.routes, [])
  assert.equal(context.routes.length, 1)
  assert.equal(aborted.length, 1)
})

test('check WebSocket routes on the context and every page connect only what the guard allows', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  const popup = fakePage()
  context.listeners.page(popup)
  const events = []
  const socket = (url) => ({
    url: () => url,
    close: () => events.push(['close', url]),
    connectToServer: () => {
      events.push(['connect', url])
      return { send: () => {} }
    },
  })
  const connect = (ws) => ws.connectToServer()
  await context.routeWebSocket(/.*/, connect)
  await popup.routeWebSocket(/.*/, connect)
  assert.equal(context.sockets.length, 2)
  const local = 'ws://127.0.0.1:41234/api/history'
  for (const target of [context, popup]) {
    const { handler } = target.sockets.at(-1)
    assert.deepEqual(Object.keys(handler(socket(local))), ['send'])
    assert.throws(() => handler(socket('wss://private-box.lan/live')), (error) => {
      assert.equal(error.message, 'the guard refused connectToServer: foreign host')
      return true
    })
    assert.throws(() => handler(socket(`ws://127.0.0.1:41234/api/gallery/${OTHER}`)), /content: \/api\/gallery\/\{id\}/)
  }
  assert.deepEqual(
    events.map(([kind]) => kind),
    ['connect', 'close', 'close', 'connect', 'close', 'close'],
  )
  assert.deepEqual(summarize(aborted), [
    { method: 'WEBSOCKET', reason: 'foreign host', count: 2 },
    { method: 'WEBSOCKET', reason: 'content: /api/gallery/{id}', count: 2 },
  ])
})

test('a leaked entry is listed as soon as its response arrives, as not mocked until proven', async () => {
  const context = fakeContext()
  const { leaked } = await guardContext(context, { serverUrl: SERVER })
  let answer
  const response = fakeResponse('/tn/abc.webp')
  response.serverAddr = () => new Promise((resolve) => (answer = resolve))
  const done = context.listeners.response(response)
  assert.equal(leaked.length, 1)
  assert.equal(leaked[0].mocked, false)
  answer(null)
  await done
  assert.equal(leaked[0].mocked, true)
})

test('settled waits until every arrived response is marked', async () => {
  const context = fakeContext()
  const { leaked, settled } = await guardContext(context, { serverUrl: SERVER })
  const answers = []
  for (const path of ['/tn/abc.webp', '/api/gallery/777000777']) {
    const response = fakeResponse(path)
    response.serverAddr = () => new Promise((resolve) => answers.push(resolve))
    context.listeners.response(response)
  }
  let done = false
  const waiting = settled().then(() => (done = true))
  await new Promise((resolve) => setImmediate(resolve))
  assert.equal(done, false)
  for (const answer of answers) answer(null)
  await waiting
  assert.deepEqual(
    leaked.map((entry) => entry.mocked),
    [true, true],
  )
  await settled()
})

test('a refused socket whose close rejects leaves no unhandled rejection', async () => {
  const unhandled = []
  const onUnhandled = (reason) => unhandled.push(reason)
  process.on('unhandledRejection', onUnhandled)
  try {
    const context = fakeContext()
    await guardContext(context, { serverUrl: SERVER })
    const page = fakePage()
    context.listeners.page(page)
    const socket = {
      url: () => 'wss://example.com/live',
      close: () => Promise.reject(new Error('page closed')),
      connectToServer: () => {},
    }
    context.sockets[0].handler(socket)
    await page.routeWebSocket(/.*/, (ws) => assert.throws(() => ws.connectToServer(), /refused connectToServer/))
    page.sockets[0].handler(socket)
    await new Promise((resolve) => setImmediate(resolve))
    assert.deepEqual(unhandled, [])
  } finally {
    process.off('unhandledRejection', onUnhandled)
  }
})

test('an idle Settings page aborts only the expected background requests', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  for (const [path, method] of [
    ['/api/dialogue/status', 'GET'],
    ['/api/dialogue/stored?limit=20', 'GET'],
    ['/api/dialogue/old-shards', 'GET'],
    ['/api/dialogue/old-shards/remove', 'POST'],
    ['/api/dialogue/status', 'GET'],
    ['/api/model', 'GET'],
    ['/api/update', 'GET'],
    ['/tn/abc.webp', 'GET'],
  ]) {
    await send(context, path, method)
  }
  assert.equal(aborted.length, 3)
  assert.deepEqual(
    unexpectedAborts(aborted).map((entry) => entry.reason),
    ['content: /tn/{file}'],
  )
  assert.deepEqual(unexpectedAborts(aborted, []).length, 3)
  assert.ok(Object.isFrozen(EXPECTED_SETTINGS_ABORTS))
})

test('summarize counts entries by method and reason and quotes no URL', async () => {
  const context = fakeContext()
  const { aborted, leaked } = await checked.guardContext(context, {
    serverUrl: SERVER,
    allow: ['content'],
    galleryId: GALLERY,
  })
  const placeholder = FIXTURE
  await send(context, `/api/cards?ids=${placeholder}`)
  await send(context, `/api/cards?ids=${placeholder}5`)
  await send(context, `/api/gallery/${placeholder}/`)
  await send(context, `/tn/wide/${OTHER_HASH}.avif`)
  await send(context, `/api/gallery/${GALLERY}`, 'GET', new Error(`failed at /api/gallery/${placeholder}`))
  await context.listeners.response(fakeResponse(`/api/artists/${placeholder}`))
  await context.listeners.response(fakeResponse(`/api/artists/${placeholder}`, 'GET', { serverAddr: null }))
  assert.deepEqual(summarize(aborted), [
    { method: 'GET', reason: 'content: /api/cards', count: 2 },
    { method: 'GET', reason: 'unclassified path', count: 1 },
    { method: 'GET', reason: 'content: /tn/wide/{file}', count: 1 },
    { method: 'GET', reason: 'detail fetch failed', count: 1 },
  ])
  assert.deepEqual(summarize(leaked), [
    { method: 'GET', reason: 'content: /api/artists/{name}', mocked: false, count: 1 },
    { method: 'GET', reason: 'content: /api/artists/{name}', mocked: true, count: 1 },
  ])
  const quoted = JSON.stringify([summarize(aborted), summarize(leaked)])
  assert.doesNotMatch(quoted, new RegExp(`${placeholder}|${OTHER_HASH}|${GALLERY}|${CHECK_GALLERY_MARK}`))
  assert.deepEqual(summarize([]), [])
})

test('summarize is an allowlist: hosts, schemes, methods and unknown reasons lose their text', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  for (const [url, method] of [
    ['http://private-box.lan:8080/x', 'GET'],
    ['http://10.20.30.40:8080/', 'GET'],
    ['http://127.0.0.1:9999/', 'GET'],
    ['ftp://example.com/x', 'GET'],
    ['ftp://127.0.0.1:41234/x', 'GET'],
    [`${SERVER}api/history`, `X${OTHER}`],
    [`${SERVER}api/history`, 'PATCH'],
  ]) {
    const route = fakeRoute(url, method)
    await context.routes[0].handler(route)
  }
  const crafted = [
    { url: SERVER, method: 'GET', reason: `content: /api/gallery/${OTHER}` },
    { url: SERVER, method: 'GET', reason: `action nope: /api/quit` },
    { url: SERVER, method: 'GET', reason: `unclassified method GET on /api/gallery/${OTHER}` },
    { url: SERVER, method: 'GET', reason: `something new ${OTHER}` },
  ]
  assert.deepEqual(summarize([...aborted, ...crafted]), [
    { method: 'GET', reason: 'foreign host', count: 2 },
    { method: 'GET', reason: 'foreign host 127.0.0.1:9999', count: 1 },
    { method: 'GET', reason: 'protocol', count: 1 },
    { method: 'GET', reason: 'protocol ftp:', count: 1 },
    { method: 'other method', reason: 'unclassified method', count: 1 },
    { method: 'PATCH', reason: 'unclassified method PATCH on /api/history', count: 1 },
    { method: 'GET', reason: 'other reason', count: 3 },
    { method: 'GET', reason: 'unclassified method', count: 1 },
  ])
  const quoted = JSON.stringify(summarize([...aborted, ...crafted]))
  assert.doesNotMatch(quoted, new RegExp(`${OTHER}|private-box|10\\.20|8080`))
})

test('expectedAborts names expected aborts by route, never by id', () => {
  const near = expectedAborts(['GET /api/keywords/{id}/near'])
  assert.deepEqual(near, [{ method: 'GET', reason: 'content: /api/keywords/{id}/near' }])
  assert.ok(Object.isFrozen(near) && Object.isFrozen(near[0]))
  assert.deepEqual(expectedAborts(['GET /api/search', 'POST /api/update/check']), [
    { method: 'GET', reason: 'search: /api/search' },
    { method: 'POST', reason: 'action update.check: /api/update/check' },
  ])
  assert.deepEqual(expectedAborts(['GET /api/dialogue/status']), EXPECTED_SETTINGS_ABORTS)
  assert.deepEqual(expectedAborts(['HEAD /api/gallery/{id}']), [
    { method: 'HEAD', reason: 'content: /api/gallery/{id}' },
  ])
  for (const name of [
    `GET /api/keywords/${OTHER}/near`,
    'POST /api/keywords/{id}/near',
    'GET /api/history',
    'HEAD /api/history',
    '/api/keywords/{id}/near',
    'get /api/keywords/{id}/near',
    'constructor /api/search',
    'toString /api/search',
    42,
  ]) {
    assert.throws(
      () => expectedAborts(['GET /api/search', name]),
      (error) => {
        assert.match(error.message, /not an expected abort: name 2 is not a blocked method and route pattern/)
        assert.ok(!error.message.includes(String(name)), String(name))
        assert.doesNotMatch(error.message, new RegExp(OTHER))
        return true
      },
      String(name),
    )
  }
  assert.throws(() => expectedAborts('GET /api/search'), /array/)
})

test('a gallery check declares the near-works abort by name', async () => {
  const context = fakeContext()
  const { aborted } = await checked.guardContext(context, {
    serverUrl: SERVER,
    allow: ['content'],
    galleryId: GALLERY,
  })
  await send(context, `/api/keywords/${GALLERY}/near`)
  await send(context, '/api/dialogue/status')
  await send(context, `/api/keywords/${OTHER}/near`)
  await send(context, `/api/cards?ids=${OTHER}`)
  const expected = [...EXPECTED_SETTINGS_ABORTS, ...expectedAborts(['GET /api/keywords/{id}/near'])]
  assert.deepEqual(
    unexpectedAborts(aborted, expected).map((entry) => entry.reason),
    ['content: /api/cards'],
  )
})

test('newGuardedContext forces service workers off and guards the context', async () => {
  const made = []
  const browser = {
    newContext: async (options) => {
      made.push(options)
      return fakeContext()
    },
  }
  const { context, aborted, leaked } = await newGuardedContext(browser, {
    serverUrl: SERVER,
    serviceWorkers: 'allow',
    locale: 'ja-JP',
  })
  assert.deepEqual(made, [{ serviceWorkers: 'block', locale: 'ja-JP' }])
  assert.equal(context.routes.length, 1)
  assert.deepEqual([aborted, leaked], [[], []])
  await openChecked(context, `${SERVER}#/settings`)
  assert.deepEqual(context.opened, [`${SERVER}#/settings`])
})

test('newGuardedContext closes the context when the guard refuses', async () => {
  const context = fakeContext()
  const browser = { newContext: async () => context }
  await assert.rejects(newGuardedContext(browser, { serverUrl: SERVER, allow: ['nope'] }), /unknown allow/)
  assert.equal(context.closed, true)
})

test('blockReason refuses other protocols and bad URLs', () => {
  const server = new URL(SERVER)
  assert.match(blockReason('ftp://127.0.0.1:41234/', 'GET', server), /protocol/)
  assert.equal(blockReason('not a url', 'GET', server), 'unparsable URL')
  assert.equal(blockReason(`${SERVER}api/downloads/${OTHER}`, 'post', server), 'content: /api/downloads/{id}')
})

test('isOpenable allows only screens that show no works', () => {
  for (const hash of ['#/settings', '#/favorites', '#/history', '#/downloads', '#/history?x=1']) {
    assert.equal(isOpenable(`${SERVER}${hash}`), true, hash)
  }
  for (const hash of [
    '',
    '#',
    '#/',
    '#/?q=glasses',
    `#/g/${OTHER}`,
    `#/g/${OTHER}?p=3`,
    '#/artist/someone',
    '#/series/something',
    '#/keyword/word',
    '#/dialogue?q=hello',
    `#/settings/../g/${OTHER}`,
  ]) {
    assert.equal(isOpenable(`${SERVER}${hash}`), false, hash)
  }
  assert.equal(isOpenable('not a url'), false)
})

test('openChecked refuses an unguarded context', async () => {
  const context = fakeContext()
  await assert.rejects(openChecked(context, `${SERVER}#/settings`), /needs a context/)
  assert.deepEqual(context.opened, [])
})

test('openChecked opens allowed screens on the server and refuses the rest', async () => {
  const context = fakeContext()
  await guardContext(context, { serverUrl: SERVER })
  await openChecked(context, `${SERVER}#/settings`)
  assert.deepEqual(context.opened, [`${SERVER}#/settings`])
  for (const url of [
    `${SERVER}#/g/${OTHER}`,
    SERVER,
    'http://127.0.0.1:9999/#/settings',
    'http://localhost:41234/#/settings',
    'data:text/html,x#/settings',
    `${SERVER}api/cards#/settings`,
  ]) {
    await assert.rejects(openChecked(context, url), /refuses/, url)
  }
  assert.equal(context.opened.length, 1)
})

test('openChecked opens the check gallery with content and the search screen with search', async () => {
  const { guardContext, openChecked } = checked
  const context = fakeContext()
  await guardContext(context, { serverUrl: SERVER, allow: ['content', 'search'], galleryId: GALLERY })
  await openChecked(context, `${SERVER}#/g/${GALLERY}?p=2`)
  await openChecked(context, `${SERVER}#/?q=glasses`)
  await openChecked(context, SERVER)
  await assert.rejects(openChecked(context, `${SERVER}#/g/${OTHER}`), /refuses/)
  await assert.rejects(openChecked(context, `${SERVER}#/artist/someone`), (error) => {
    const screens = `#/settings, #/favorites, #/history, #/downloads, #/, #/g/${CHECK_GALLERY_MARK}`
    assert.ok(error.message.includes(`only ${screens} may be opened`), error.message)
    return true
  })
  assert.equal(context.opened.length, 3)
})

test('openChecked closes the page and quotes no address when navigation fails', async () => {
  const { guardContext, openChecked } = checked
  const context = fakeContext()
  await guardContext(context, { serverUrl: SERVER, allow: ['content'], galleryId: GALLERY, mockedWorks: [FIXTURE] })
  let closed = false
  context.newPage = async () =>
    fakeRoutes({
      goto: async (url) => {
        throw new Error(`net::ERR_ABORTED at ${url}`)
      },
      close: async () => {
        closed = true
      },
    })
  for (const id of [GALLERY, FIXTURE]) {
    closed = false
    await assert.rejects(openChecked(context, `${SERVER}#/g/${id}`), (error) => {
      assert.doesNotMatch(error.message, new RegExp(`${id}|${CHECK_GALLERY_MARK}|127\\.0\\.0\\.1`))
      assert.equal(error.message, 'openChecked could not open the screen (Error)')
      return true
    })
    assert.equal(closed, true)
  }
})
