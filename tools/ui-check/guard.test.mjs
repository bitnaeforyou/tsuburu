import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import {
  ACTIONS,
  CHECK_GALLERY_MARK,
  EXPECTED_SETTINGS_ABORTS,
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

const SERVER = 'http://127.0.0.1:41234/'
const GALLERY = '0'
/** Stands in for the gitignored check gallery id in the masking tests. */
const SECRET_GALLERY = '4242'
const PAGE_HASH = 'a'.repeat(64)
const COVER_HASH = 'b'.repeat(64)
const OTHER_HASH = 'c'.repeat(64)

/** The `route` and `unroute` a Playwright context and page share. */
function fakeRoutes(target) {
  target.routes = []
  target.route = async (pattern, handler) => target.routes.push({ pattern, handler })
  target.unroute = async (pattern, handler) => {
    target.routes = target.routes.filter((entry) => entry.pattern !== pattern || entry.handler !== handler)
  }
  return target
}

function fakePage(opened = []) {
  return fakeRoutes({ goto: async (url) => opened.push(url), close: async () => {} })
}

function fakeContext({ pages = [], webSockets = true } = {}) {
  const sockets = []
  const opened = []
  const listeners = {}
  const context = fakeRoutes({
    sockets,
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
  if (webSockets) context.routeWebSocket = async (pattern, handler) => sockets.push({ pattern, handler })
  return context
}

function fakeRoute(url, method = 'GET', answer = '') {
  const outcome = { aborted: null, passed: false, fulfilled: null, fetched: false, continued: null }
  const fetch = async () => {
    if (answer instanceof Error) throw answer
    outcome.fetched = true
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
    fallback: async () => {
      outcome.passed = true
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
function routerChain(source) {
  const start = source.indexOf('Router::new()')
  const end = source.indexOf('.with_state(', start)
  assert.ok(start >= 0 && end > start, 'the router chain in lib.rs was not found')
  return source.slice(start, end).replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, ' ')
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
  assert.doesNotMatch(source, /\.(nest|nest_service|merge|route_service)\(/)
  assert.ok(routerTable().length > 50)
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
  assert.equal(classify('/api/downloads/0', 'GET').kind, 'local')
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
    await assert.rejects(guardContext(fakeContext(), { serverUrl }), /serverUrl/, serverUrl)
  }
})

test('aborts every content, search and action route by default', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  const blocked = [
    ['/tn/abc.webp', 'GET'],
    ['/tn/wide/abc.webp', 'GET'],
    ['/img/abc.avif?id=0', 'GET'],
    ['/api/gallery/0', 'GET'],
    ['/api/cards?ids=0', 'GET'],
    ['/api/search?q=glasses', 'GET'],
    ['/api/words?q=gla', 'GET'],
    ['/api/artists/someone', 'GET'],
    ['/api/artists/someone', 'HEAD'],
    ['/api/series/something', 'GET'],
    ['/api/downloads/0', 'POST'],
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
    ['/api/downloads/0', 'GET'],
    ['/api/downloads/0', 'DELETE'],
    ['/api/downloads', 'GET'],
    ['/api/dialogue/corpus', 'GET'],
    ['/api/dialogue/pack', 'GET'],
    ['/api/dialogue/stored?limit=20', 'GET'],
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
    ['/api/favorites/0', 'GET'],
  ]) {
    const outcome = await send(context, path, method)
    assert.equal(outcome.aborted, 'blockedbyclient', `${method} ${path}`)
  }
  assert.match(aborted[0].reason, /^unclassified path/)
  assert.match(aborted[3].reason, /^unclassified method POST/)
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
  await assert.rejects(guardContext(fakeContext(), { serverUrl: SERVER, allow: 'quit' }), /array/)
})

test('content needs a gallery id, and a gallery id needs content', async () => {
  await assert.rejects(guardContext(fakeContext(), { serverUrl: SERVER, allow: ['content'] }), /galleryId/)
  await assert.rejects(guardContext(fakeContext(), { serverUrl: SERVER, galleryId: GALLERY }), /galleryId/)
  await assert.rejects(
    guardContext(fakeContext(), { serverUrl: SERVER, allow: ['content'], galleryId: '12/../3' }),
    /work number/,
  )
})

test('content opens only the check gallery and the images its details name', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER, allow: ['content'], galleryId: GALLERY })
  assert.equal((await send(context, `/tn/${PAGE_HASH}.avif`)).aborted, 'blockedbyclient')

  const details = JSON.stringify({ id: 0, pages: [{ src: `/img/${PAGE_HASH}.avif` }] })
  const gallery = await send(context, `/api/gallery/${GALLERY}?lang=en`, 'GET', details)
  assert.equal(gallery.fulfilled.body, details)
  const card = JSON.stringify([{ id: 0, thumbnail: `/tn/wide/${COVER_HASH}.avif` }])
  assert.equal((await send(context, `/api/cards?ids=${GALLERY}`, 'GET', card)).fulfilled.body, card)

  for (const path of [`/img/${PAGE_HASH}.avif`, `/tn/${PAGE_HASH}.avif`, `/tn/wide/${COVER_HASH}.avif`]) {
    assert.equal((await send(context, path)).passed, true, path)
  }
  assert.equal((await send(context, `/api/downloads/${GALLERY}`, 'POST')).passed, true)
  assert.equal((await send(context, `/api/keywords/${GALLERY}`)).passed, true)

  for (const [path, method] of [
    [`/img/${OTHER_HASH}.avif`, 'GET'],
    ['/api/gallery/1', 'GET'],
    ['/api/gallery/00', 'GET'],
    [`/api/cards?ids=${GALLERY},1`, 'GET'],
    [`/api/cards?ids=${GALLERY}&ids=1`, 'GET'],
    [`/api/cards?ids=${GALLERY}&ids=${GALLERY}`, 'GET'],
    ['/api/downloads/1', 'POST'],
    [`/api/keywords/${GALLERY}/near`, 'GET'],
    ['/api/search?q=glasses', 'GET'],
  ]) {
    assert.equal((await send(context, path, method)).aborted, 'blockedbyclient', `${method} ${path}`)
  }
  assert.equal(aborted.length, 10)
})

test('a failed detail fetch is aborted and recorded, not left hanging', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER, allow: ['content'], galleryId: GALLERY })
  const outcome = await send(context, `/api/gallery/${GALLERY}`, 'GET', new Error('Timeout 30000ms exceeded'))
  assert.equal(outcome.aborted, 'failed')
  assert.equal(outcome.fulfilled, null)
  assert.equal(aborted.length, 1)
  assert.equal(aborted[0].reason, 'detail fetch failed: Timeout 30000ms exceeded')
})

test('the check gallery id is masked in every recorded entry and error', async () => {
  const context = fakeContext()
  const { aborted, leaked } = await guardContext(context, {
    serverUrl: SERVER,
    allow: ['content'],
    galleryId: SECRET_GALLERY,
  })
  await send(context, `/api/keywords/${SECRET_GALLERY}/near`)
  await send(context, `/api/gallery/${SECRET_GALLERY}/`)
  await send(context, `/api/gallery/${SECRET_GALLERY}`, 'GET', new Error(`failed for /api/gallery/${SECRET_GALLERY}`))
  await send(context, '/api/gallery/14242')
  await context.listeners.response(fakeResponse(`/api/keywords/${SECRET_GALLERY}/near`))
  const evidence = JSON.stringify({ aborted, leaked })
  assert.doesNotMatch(evidence, new RegExp(`(?<!\\d)${SECRET_GALLERY}(?!\\d)`))
  assert.equal(aborted[0].url, `${SERVER}api/keywords/${CHECK_GALLERY_MARK}/near`)
  assert.match(aborted[1].reason, new RegExp(`^unclassified path /api/gallery/${CHECK_GALLERY_MARK}/$`))
  assert.match(aborted[2].reason, new RegExp(`${CHECK_GALLERY_MARK}$`))
  assert.match(aborted[3].url, /\/api\/gallery\/14242$/)
  assert.match(leaked[0].url, new RegExp(CHECK_GALLERY_MARK))

  await assert.rejects(openChecked(context, `${SERVER}#/g/9999`), (error) => {
    assert.doesNotMatch(error.message, /9999|4242/)
    assert.match(error.message, new RegExp(`#/g/${CHECK_GALLERY_MARK}`))
    return true
  })
  await assert.rejects(
    guardContext(fakeContext(), { serverUrl: SERVER, allow: ['content'], galleryId: '4242/../7' }),
    (error) => !/4242|\/7/.test(error.message),
  )
  assert.equal(maskGalleryId(`a ${SECRET_GALLERY} b`, null), `a ${SECRET_GALLERY} b`)
})

test('search opens only the search routes', async () => {
  const context = fakeContext()
  await guardContext(context, { serverUrl: SERVER, allow: ['search'] })
  assert.equal((await send(context, '/api/search?q=glasses')).passed, true)
  assert.equal((await send(context, '/api/words?q=gla')).passed, true)
  assert.equal((await send(context, '/api/cards?ids=1,2')).aborted, 'blockedbyclient')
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

test('an idle Settings page aborts only the expected background requests', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  for (const [path, method] of [
    ['/api/dialogue/status', 'GET'],
    ['/api/dialogue/stored?limit=20', 'GET'],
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
  const { aborted, leaked } = await guardContext(context, {
    serverUrl: SERVER,
    allow: ['content'],
    galleryId: SECRET_GALLERY,
  })
  const placeholder = '777000777'
  await send(context, `/api/cards?ids=${placeholder}`)
  await send(context, `/api/cards?ids=${placeholder}5`)
  await send(context, `/api/gallery/${placeholder}/`)
  await send(context, `/tn/wide/${OTHER_HASH}.avif`)
  await send(context, `/api/gallery/${SECRET_GALLERY}`, 'GET', new Error(`failed at /api/gallery/${placeholder}`))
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
  assert.doesNotMatch(quoted, new RegExp(`${placeholder}|${OTHER_HASH}|${SECRET_GALLERY}|${CHECK_GALLERY_MARK}`))
  assert.deepEqual(summarize([]), [])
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
  for (const name of [
    'GET /api/keywords/12/near',
    'POST /api/keywords/{id}/near',
    'GET /api/history',
    '/api/keywords/{id}/near',
    'get /api/keywords/{id}/near',
  ]) {
    assert.throws(() => expectedAborts([name]), /expected abort/, name)
  }
  assert.throws(() => expectedAborts('GET /api/search'), /array/)
})

test('a gallery check declares the near-works abort by name', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER, allow: ['content'], galleryId: GALLERY })
  await send(context, `/api/keywords/${GALLERY}/near`)
  await send(context, '/api/dialogue/status')
  await send(context, '/api/keywords/1/near')
  await send(context, '/api/cards?ids=1')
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
  assert.equal(blockReason(`${SERVER}api/downloads/0`, 'post', server), 'content: /api/downloads/{id}')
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
    '#/g/0',
    '#/g/0?p=3',
    '#/artist/someone',
    '#/series/something',
    '#/keyword/word',
    '#/dialogue?q=hello',
    '#/settings/../g/0',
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
    `${SERVER}#/g/0`,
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
  const context = fakeContext()
  await guardContext(context, { serverUrl: SERVER, allow: ['content', 'search'], galleryId: GALLERY })
  await openChecked(context, `${SERVER}#/g/${GALLERY}?p=2`)
  await openChecked(context, `${SERVER}#/?q=glasses`)
  await openChecked(context, SERVER)
  await assert.rejects(openChecked(context, `${SERVER}#/g/1`), /refuses/)
  await assert.rejects(openChecked(context, `${SERVER}#/artist/someone`), (error) => {
    const screens = `#/settings, #/favorites, #/history, #/downloads, #/, #/g/${CHECK_GALLERY_MARK}`
    assert.ok(error.message.includes(`only ${screens} may be opened`), error.message)
    return true
  })
  assert.equal(context.opened.length, 3)
})

test('openChecked closes the page and masks the id when navigation fails', async () => {
  const context = fakeContext()
  await guardContext(context, { serverUrl: SERVER, allow: ['content'], galleryId: SECRET_GALLERY })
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
  await assert.rejects(openChecked(context, `${SERVER}#/g/${SECRET_GALLERY}`), (error) => {
    assert.doesNotMatch(error.message, /4242/)
    assert.match(error.message, /could not open/)
    return true
  })
  assert.equal(closed, true)
})
