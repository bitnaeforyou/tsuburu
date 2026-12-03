/// What the client sends the server, where that differs from what was typed.

import { afterEach, describe, expect, test, vi } from 'vitest'
import { findDownloads } from './api'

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
