/// Recent searches, kept results and scroll places are held by the server;
/// these check what is sent to it, and when nothing is.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'

type Call = { method: string; url: string; body: unknown }

let calls: Call[]
/// Answers by method and path; a missing one answers 500 as an unavailable
/// history file does.
let answers: Record<string, () => Response>

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { 'content-type': 'application/json' },
  })

const unavailable = () =>
  json({ error: 'storage', message: 'reading history (history.redb): unavailable' }, 500)

const stored = { searches: ['kept'], results: [['k', { ids: [1] }]], scroll: [['home', 300]] }

async function fresh() {
  vi.resetModules()
  return await import('./traces')
}

beforeEach(() => {
  calls = []
  answers = { 'GET /api/traces': () => json(stored) }
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET'
      calls.push({
        method,
        url,
        body: typeof init?.body === 'string' ? JSON.parse(init.body) : undefined,
      })
      const path = url.split('?')[0]
      return (answers[`${method} ${path}`] ?? unavailable)()
    }),
  )
  vi.spyOn(console, 'warn').mockImplementation(() => {})
  localStorage.clear()
})

afterEach(() => {
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('reading the server copy', () => {
  test('fills what the page shows', async () => {
    const traces = await fresh()
    await traces.hydrate()
    expect(traces.held).toEqual({
      searches: ['kept'],
      results: [['k', { ids: [1] }]],
      scroll: { home: 300 },
    })
  })

  test('sends nothing before it has been read', async () => {
    const traces = await fresh()
    traces.rememberSearch('q')
    traces.markScroll('home', 5)
    traces.keepResults([])
    await traces.settled()
    expect(calls).toEqual([])
  })

  test('without the history file, keeps everything for the visit only', async () => {
    answers = {}
    const traces = await fresh()
    await traces.hydrate()
    traces.markScroll('home', 5)
    traces.keepResults([['q', {}]])
    await traces.settled()
    expect(calls.map((c) => c.method)).toEqual(['GET'])
    expect(traces.held.scroll).toEqual({ home: 5 })
    expect(localStorage.length).toBe(0)
  })

  test('gives up on a server that does not answer, and the page still opens', async () => {
    vi.useFakeTimers()
    vi.stubGlobal(
      'fetch',
      vi.fn(
        (_url: string, init?: RequestInit) =>
          new Promise((_resolve, reject) =>
            init?.signal?.addEventListener('abort', () =>
              reject(new DOMException('gave up', 'AbortError')),
            ),
          ),
      ),
    )
    const traces = await fresh()
    const done = traces.hydrate()
    await vi.advanceTimersByTimeAsync(2000)
    await expect(done).resolves.toBeUndefined()
    expect(traces.held.searches).toEqual([])
    vi.useRealTimers()
  })
})

describe('changes', () => {
  beforeEach(() => {
    answers['POST /api/traces/searches'] = () => json({ searches: ['q', 'kept'] })
    answers['DELETE /api/traces/searches'] = () => json({ searches: [] })
    answers['PUT /api/traces/results'] = () => json({ kept: 1 })
    answers['PUT /api/traces/scroll'] = () => json({})
  })

  test('go out in the order they were made', async () => {
    const traces = await fresh()
    await traces.hydrate()
    traces.keepResults([['a', {}]])
    traces.rememberSearch('q')
    traces.markScroll('home', 40)
    traces.keepResults([['b', {}]])
    traces.forgetSearches('q')
    await traces.settled()
    expect(calls.slice(1).map((c) => `${c.method} ${c.url}`)).toEqual([
      'PUT /api/traces/results',
      'POST /api/traces/searches',
      'PUT /api/traces/scroll',
      'PUT /api/traces/results',
      'DELETE /api/traces/searches?query=q',
    ])
    expect(calls[4].body).toEqual([['b', {}]])
    expect(calls[3].body).toEqual({ key: 'home', y: 40 })
  })

  test("take the server's list of searches once nothing later is waiting", async () => {
    const traces = await fresh()
    await traces.hydrate()
    traces.rememberSearch('q')
    await traces.settled()
    expect(traces.held.searches).toEqual(['q', 'kept'])
  })

  test('a failed write keeps the copy here and is reported once', async () => {
    delete answers['PUT /api/traces/scroll']
    const traces = await fresh()
    await traces.hydrate()
    traces.markScroll('a', 1)
    traces.markScroll('b', 2)
    await traces.settled()
    expect(traces.held.scroll).toMatchObject({ a: 1, b: 2 })
    expect(console.warn).toHaveBeenCalledTimes(1)
  })
})

describe('moving what the page kept itself before', () => {
  const imported = { searches: ['new', 'old'], results: [['old', {}]], scroll: [['home', 70]] }

  function keepOld() {
    localStorage.setItem('tsuburu.recent', JSON.stringify(['old']))
    localStorage.setItem('tsuburu.results', JSON.stringify([['old', {}]]))
    localStorage.setItem('tsuburu.scroll', JSON.stringify({ home: 70, bad: 'x' }))
  }

  const oldKeys = () =>
    ['tsuburu.recent', 'tsuburu.results', 'tsuburu.scroll'].filter(
      (key) => localStorage.getItem(key) !== null,
    )

  test('sends it, and removes it only once the server has it', async () => {
    keepOld()
    answers['POST /api/traces/import'] = () => {
      expect(oldKeys()).toHaveLength(3)
      return json(imported)
    }
    const traces = await fresh()
    await traces.hydrate()
    expect(calls[1]).toEqual({
      method: 'POST',
      url: '/api/traces/import',
      body: { searches: ['old'], results: [['old', {}]], scroll: [['home', 70]] },
    })
    expect(oldKeys()).toEqual([])
    expect(traces.held.searches).toEqual(['new', 'old'])
    expect(traces.held.scroll).toEqual({ home: 70 })
  })

  test('keeps it when the server cannot take it', async () => {
    keepOld()
    const traces = await fresh()
    await traces.hydrate()
    expect(calls.map((c) => c.url)).toEqual(['/api/traces', '/api/traces/import'])
    expect(oldKeys()).toHaveLength(3)
    expect(traces.held.searches).toEqual(['kept'])
  })

  test('keeps it when the request does not arrive', async () => {
    keepOld()
    const traces = await fresh()
    const answer = globalThis.fetch as ReturnType<typeof vi.fn>
    answer.mockImplementation(async (url: string) => {
      if (url === '/api/traces') return json(stored)
      throw new TypeError('Failed to fetch')
    })
    await traces.hydrate()
    expect(oldKeys()).toHaveLength(3)
  })

  test('without the history file, neither reads it nor removes it', async () => {
    keepOld()
    answers = {}
    const traces = await fresh()
    await traces.hydrate()
    expect(calls.map((c) => c.url)).toEqual(['/api/traces'])
    expect(oldKeys()).toHaveLength(3)
    expect(traces.held.searches).toEqual([])
  })

  test('sends nothing when there is nothing', async () => {
    const traces = await fresh()
    await traces.hydrate()
    expect(calls.map((c) => c.url)).toEqual(['/api/traces'])
  })

  test('sends what reads and removes what does not', async () => {
    localStorage.setItem('tsuburu.recent', '{broken')
    localStorage.setItem('tsuburu.scroll', JSON.stringify({ home: 5 }))
    answers['POST /api/traces/import'] = () => json(imported)
    const traces = await fresh()
    await traces.hydrate()
    expect(calls[1].body).toEqual({ scroll: [['home', 5]] })
    expect(oldKeys()).toEqual([])
  })

  test('is done once: the next load finds nothing to send', async () => {
    keepOld()
    answers['POST /api/traces/import'] = () => json(imported)
    await (await fresh()).hydrate()
    calls = []
    await (await fresh()).hydrate()
    expect(calls.map((c) => c.url)).toEqual(['/api/traces'])
  })
})
