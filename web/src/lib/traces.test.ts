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

/// The fetch every test starts with: records the call and answers from
/// `answers`.
async function serve(url: string, init?: RequestInit): Promise<Response> {
  const method = init?.method ?? 'GET'
  calls.push({
    method,
    url,
    body: typeof init?.body === 'string' ? JSON.parse(init.body) : undefined,
  })
  const path = url.split('?')[0]
  return (answers[`${method} ${path}`] ?? unavailable)()
}

beforeEach(() => {
  calls = []
  answers = { 'GET /api/traces': () => json(stored) }
  vi.stubGlobal('fetch', vi.fn(serve))
  vi.spyOn(console, 'warn').mockImplementation(() => {})
  localStorage.clear()
})

afterEach(() => {
  vi.useRealTimers()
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
  })
})

/// A fetch that answers `answer` after `ms`, or rejects when aborted first.
function later(ms: number, answer: () => Response, init?: RequestInit): Promise<Response> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => resolve(answer()), ms)
    init?.signal?.addEventListener('abort', () => {
      clearTimeout(timer)
      reject(new DOMException('gave up', 'AbortError'))
    })
  })
}

describe('the first screen', () => {
  test('waits two seconds in all, and a slow move finishes after it', async () => {
    vi.useFakeTimers()
    localStorage.setItem('tsuburu.recent', JSON.stringify(['old']))
    const imported = { searches: ['kept', 'old'], results: [], scroll: [] }
    vi.stubGlobal(
      'fetch',
      vi.fn((url: string, init?: RequestInit) =>
        url === '/api/traces'
          ? later(1500, () => json(stored), init)
          : later(1500, () => json(imported), init),
      ),
    )
    const traces = await fresh()
    let drawn = false
    void traces.hydrate().then(() => (drawn = true))
    await vi.advanceTimersByTimeAsync(1999)
    expect(drawn).toBe(false)
    await vi.advanceTimersByTimeAsync(1)
    expect(drawn).toBe(true)
    expect(localStorage.getItem('tsuburu.recent')).not.toBeNull()
    await vi.advanceTimersByTimeAsync(1000)
    expect(localStorage.getItem('tsuburu.recent')).toBeNull()
    expect(traces.held.searches).toEqual(['kept', 'old'])
  })

  test('a move answered late does not undo a change made since', async () => {
    vi.useFakeTimers()
    localStorage.setItem('tsuburu.scroll', JSON.stringify({ home: 70 }))
    const imported = { searches: ['kept'], results: [], scroll: [['home', 70]] }
    vi.stubGlobal(
      'fetch',
      vi.fn((url: string, init?: RequestInit) => {
        if (url === '/api/traces') return Promise.resolve(json(stored))
        if (url === '/api/traces/import') return later(3000, () => json(imported), init)
        return Promise.resolve(json({}))
      }),
    )
    const traces = await fresh()
    const done = traces.hydrate()
    await vi.advanceTimersByTimeAsync(2000)
    await done
    traces.markScroll('home', 5)
    await vi.advanceTimersByTimeAsync(1000)
    expect(localStorage.getItem('tsuburu.scroll')).toBeNull()
    expect(traces.held.scroll).toEqual({ home: 5 })
  })
})

describe('a first read that fails', () => {
  beforeEach(() => {
    answers['PUT /api/traces/scroll'] = () => json({})
    answers['POST /api/traces/searches'] = () => json({ searches: ['q', 'kept'] })
  })

  function failFirstRead() {
    const answer = globalThis.fetch as ReturnType<typeof vi.fn>
    let failed = false
    answer.mockImplementation(async (url: string, init?: RequestInit) => {
      if (url === '/api/traces' && !failed) {
        failed = true
        calls.push({ method: 'GET', url, body: undefined })
        throw new TypeError('Failed to fetch')
      }
      return serve(url, init)
    })
  }

  test('is tried again on the next change, which is then sent', async () => {
    failFirstRead()
    const traces = await fresh()
    await traces.hydrate()
    traces.markScroll('home', 5)
    await vi.waitFor(() => expect(calls.map((c) => c.url)).toContain('/api/traces/scroll'))
    await traces.settled()
    expect(calls.map((c) => `${c.method} ${c.url}`)).toEqual([
      'GET /api/traces',
      'GET /api/traces',
      'PUT /api/traces/scroll',
    ])
    expect(traces.held.scroll).toEqual({ home: 5 })
    expect(traces.held.searches).toEqual(['kept'])
  })

  test('is tried again when the page is shown again', async () => {
    failFirstRead()
    // Called directly: every module loaded by an earlier test listens too.
    const listen = vi.spyOn(document, 'addEventListener')
    const traces = await fresh()
    const shown = listen.mock.calls.find(([type]) => type === 'visibilitychange')![1] as () => void
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible')
    await traces.hydrate()
    expect(traces.held.searches).toEqual([])
    shown()
    await vi.waitFor(() => expect(traces.held.searches).toEqual(['kept']))
    traces.rememberSearch('q')
    await traces.settled()
    expect(calls.map((c) => c.url)).toEqual([
      '/api/traces',
      '/api/traces',
      '/api/traces/searches',
    ])
  })

  test('moves what the page kept itself only after the changes made meanwhile are sent', async () => {
    localStorage.setItem('tsuburu.scroll', JSON.stringify({ home: 70 }))
    // The server answers the move with what it holds: the place below once
    // its write has arrived, the stored one before.
    answers['POST /api/traces/import'] = () => {
      const arrived = calls.some((c) => c.url === '/api/traces/scroll')
      return json({ searches: ['kept'], results: [], scroll: [['home', arrived ? 500 : 300]] })
    }
    failFirstRead()
    const traces = await fresh()
    await traces.hydrate()
    traces.markScroll('home', 500)
    await vi.waitFor(() => expect(localStorage.getItem('tsuburu.scroll')).toBeNull())
    await traces.settled()
    expect(calls.map((c) => `${c.method} ${c.url}`)).toEqual([
      'GET /api/traces',
      'GET /api/traces',
      'PUT /api/traces/scroll',
      'POST /api/traces/import',
    ])
    expect(traces.held.scroll).toEqual({ home: 500 })
  })

  test('that timed out is tried again too', async () => {
    vi.useFakeTimers()
    const answer = globalThis.fetch as ReturnType<typeof vi.fn>
    let reads = 0
    answer.mockImplementation((url: string, init?: RequestInit) =>
      url === '/api/traces' && reads++ === 0
        ? later(5000, () => json(stored), init)
        : serve(url, init),
    )
    const traces = await fresh()
    const done = traces.hydrate()
    await vi.advanceTimersByTimeAsync(2000)
    await done
    traces.markScroll('home', 5)
    await vi.waitFor(() => expect(calls.map((c) => c.url)).toContain('/api/traces/scroll'))
    await traces.settled()
    expect(reads).toBe(2)
    expect(traces.held.searches).toEqual(['kept'])
    expect(traces.held.scroll).toEqual({ home: 5 })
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
    traces.markScroll('home', 40.4)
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

  test('a scroll pulled past the top is sent as the top', async () => {
    const traces = await fresh()
    await traces.hydrate()
    traces.markScroll('home', -30)
    await traces.settled()
    expect(calls[1].body).toEqual({ key: 'home', y: 0 })
    expect(traces.held.scroll.home).toBe(0)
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

  test('leaves out what passes the server\'s bounds, so the body is taken', async () => {
    localStorage.setItem('tsuburu.recent', JSON.stringify(['ok', 'x'.repeat(1025)]))
    localStorage.setItem('tsuburu.results', JSON.stringify([['big', 'x'.repeat(1024 * 1024)]]))
    localStorage.setItem(
      'tsuburu.scroll',
      JSON.stringify(Object.fromEntries(Array.from({ length: 205 }, (_, i) => [`k${i}`, i]))),
    )
    answers['POST /api/traces/import'] = () => json(imported)
    const traces = await fresh()
    await traces.hydrate()
    const body = calls[1].body as { searches: string[]; results?: unknown; scroll: unknown[] }
    expect(body.searches).toEqual(['ok'])
    expect(body.results).toBeUndefined()
    expect(body.scroll).toHaveLength(200)
    expect(body.scroll[0]).toEqual(['k5', 5])
    expect(oldKeys()).toEqual([])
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
