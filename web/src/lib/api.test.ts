/// What the client sends the server, where that differs from what was typed.

import { afterEach, describe, expect, test, vi } from 'vitest'
import { findDownloads, refresh } from './api'

afterEach(() => vi.unstubAllGlobals())

describe('finding among downloads', () => {
  test('sends Hangul composed, however it was typed', async () => {
    const fetched = vi.fn(async (_path: string) => Response.json({ ids: [], untagged: 0, filling: false }))
    vi.stubGlobal('fetch', fetched)
    const typed = '여름 방학'.normalize('NFD')
    expect(typed).not.toBe('여름 방학')

    await findDownloads(typed)

    const sent = new URL(fetched.mock.calls[0][0], 'http://localhost').searchParams.get('q')
    expect(sent).toBe('여름 방학'.normalize('NFC'))
  })
})

describe('refreshing', () => {
  // A POST a browser could send cross-site without asking first is refused
  // by the server when it cannot tell where the request came from.
  test('posts JSON rather than a body any page could send', async () => {
    const fetched = vi.fn(async (_path: string, _init?: RequestInit) => new Response(null, { status: 204 }))
    vi.stubGlobal('fetch', fetched)

    await refresh()

    const init = fetched.mock.calls[0][1]
    expect(init?.method).toBe('POST')
    expect(new Headers(init?.headers).get('content-type')).toBe('application/json')
    expect(JSON.parse(String(init?.body))).toEqual({})
  })
})
