import assert from 'node:assert/strict'
import { test } from 'node:test'

import { blockReason, guardContext, isOpenable, openChecked } from './guard.mjs'

const SERVER = 'http://127.0.0.1:41234/'

function fakeContext({ pages = [] } = {}) {
  const routes = []
  const sockets = []
  const opened = []
  return {
    routes,
    sockets,
    opened,
    pages: () => pages,
    route: async (pattern, handler) => routes.push({ pattern, handler }),
    routeWebSocket: async (pattern, handler) => sockets.push({ pattern, handler }),
    newPage: async () => ({ goto: async (url) => opened.push(url) }),
  }
}

function fakeRoute(url, method = 'GET') {
  const outcome = { aborted: null, passed: false }
  return {
    outcome,
    request: () => ({ url: () => url, method: () => method }),
    abort: async (code) => {
      outcome.aborted = code
    },
    fallback: async () => {
      outcome.passed = true
    },
  }
}

async function send(context, url, method) {
  const route = fakeRoute(url, method)
  await context.routes[0].handler(route)
  return route.outcome
}

test('installs one catch-all route before any page exists', async () => {
  const context = fakeContext()
  await guardContext(context, { serverUrl: SERVER })
  assert.equal(context.routes.length, 1)
  assert.equal(context.routes[0].pattern, '**/*')
  assert.equal(context.sockets.length, 1)
})

test('refuses a context that already has a page', async () => {
  const context = fakeContext({ pages: [{}] })
  await assert.rejects(guardContext(context, { serverUrl: SERVER }), /before any page/)
  assert.equal(context.routes.length, 0)
})

test('aborts every content route and logs it', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  const blocked = [
    ['/tn/abc.webp', 'GET'],
    ['/tn/wide/abc.webp', 'GET'],
    ['/img/abc.avif?id=0', 'GET'],
    ['/api/gallery/0', 'GET'],
    ['/api/gallery?id=0', 'GET'],
    ['/api/cards?ids=0', 'GET'],
    ['/api/search?q=glasses', 'GET'],
    ['/api/artists/someone', 'GET'],
    ['/api/series/something', 'GET'],
    ['/api/downloads/0', 'POST'],
    ['/api/dialogue/enqueue', 'POST'],
    ['/api/dialogue/hunt', 'POST'],
  ]
  for (const [path, method] of blocked) {
    const outcome = await send(context, new URL(path, SERVER).href, method)
    assert.equal(outcome.aborted, 'blockedbyclient', path)
    assert.equal(outcome.passed, false, path)
  }
  assert.equal(aborted.length, blocked.length)
  assert.equal(aborted[0].url, new URL('/tn/abc.webp', SERVER).href)
  assert.equal(aborted[0].reason, 'cover thumbnails')
})

test('passes the app shell and local routes that fetch nothing', async () => {
  const context = fakeContext()
  const { aborted } = await guardContext(context, { serverUrl: SERVER })
  const allowed = [
    ['/', 'GET'],
    ['/assets/index.js', 'GET'],
    ['/api/history', 'GET'],
    ['/api/favorites', 'GET'],
    ['/api/artists/following', 'GET'],
    ['/api/artists/someone/follow', 'PUT'],
    ['/api/downloads/0', 'GET'],
    ['/api/downloads', 'GET'],
    ['/api/dialogue/status', 'GET'],
  ]
  for (const [path, method] of allowed) {
    const outcome = await send(context, new URL(path, SERVER).href, method)
    assert.equal(outcome.passed, true, path)
    assert.equal(outcome.aborted, null, path)
  }
  assert.deepEqual(aborted, [])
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
    const outcome = await send(context, url)
    assert.equal(outcome.aborted, 'blockedbyclient', url)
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
  handler(socket('ws://127.0.0.1:41234/live'))
  assert.deepEqual(events, [
    ['close', 'wss://example.com/live'],
    ['connect', 'ws://127.0.0.1:41234/live'],
  ])
  assert.equal(aborted.length, 1)
})

test('blockReason refuses other protocols and bad URLs', () => {
  const server = new URL(SERVER)
  assert.match(blockReason('ftp://127.0.0.1:41234/', 'GET', server), /protocol/)
  assert.equal(blockReason('not a url', 'GET', server), 'unparsable URL')
  assert.equal(blockReason(`${SERVER}api/downloads/0`, 'post', server), 'download start')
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

test('openChecked opens allowed screens and refuses the rest', async () => {
  const context = fakeContext()
  await openChecked(context, `${SERVER}#/settings`)
  assert.deepEqual(context.opened, [`${SERVER}#/settings`])
  await assert.rejects(openChecked(context, `${SERVER}#/g/0`), /refuses/)
  await assert.rejects(openChecked(context, SERVER), /refuses/)
  assert.equal(context.opened.length, 1)
})
