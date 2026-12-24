/// The language a reader picks is meant to still be there next time.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { preferred, remember } from './preferences'
import { parse, toSearch } from './router'

beforeEach(() => {
  localStorage.clear()
  remember({ language: 'all', kind: 'all', order: 'default' })
})

describe('what a reader usually asks for', () => {
  test('stands in for the default when the address says nothing', () => {
    remember({ language: 'korean' })
    const route = parse('#/?q=glasses')
    expect(route.name).toBe('search')
    expect(route.name === 'search' && route.language).toBe('korean')
  })

  test('loses to an address that names one', () => {
    remember({ language: 'korean' })
    const route = parse('#/?q=glasses&language=japanese')
    expect(route.name === 'search' && route.language).toBe('japanese')
  })

  test('is left out of the address, so the next launch picks it up', () => {
    remember({ language: 'korean' })
    expect(toSearch({ query: 'glasses', language: 'korean' })).toBe('#/?q=glasses')
    expect(toSearch({ query: 'glasses', language: 'all' })).toContain('language=all')
  })

  test('survives a write that only names one of the two', () => {
    remember({ language: 'korean' })
    remember({ kind: 'manga' })
    expect(preferred.language).toBe('korean')
    expect(preferred.kind).toBe('manga')
  })

  test('keeps a language another tab saved since this one loaded', () => {
    remember({ kind: 'all' })
    localStorage.setItem('tsuburu.search', '{"language":"korean"}')
    remember({ kind: 'manga' })
    expect(JSON.parse(localStorage.getItem('tsuburu.search') ?? '{}'))
      .toEqual({ language: 'korean', kind: 'manga', order: 'default' })
    expect(preferred.language).toBe('korean')
  })
})

describe('the order a reader picked', () => {
  /// The preference as a fresh launch reads it from what was stored.
  async function launchedWith(stored: string): Promise<typeof preferred> {
    localStorage.setItem('tsuburu.search', stored)
    vi.resetModules()
    return (await import('./preferences')).preferred
  }

  test('is the source\'s own order until one is picked', async () => {
    expect((await launchedWith('{"language":"korean"}')).order).toBe('default')
  })

  test('is read back after a launch', async () => {
    expect((await launchedWith('{"order":"asc"}')).order).toBe('asc')
  })

  test('falls back to the default when what was stored is not an order', async () => {
    expect((await launchedWith('{"order":"desc"}')).order).toBe('default')
    expect((await launchedWith('{"order":1}')).order).toBe('default')
  })

  test('is kept beside the language without disturbing it', () => {
    remember({ language: 'korean' })
    remember({ order: 'asc' })
    expect(preferred).toEqual({ language: 'korean', kind: 'all', order: 'asc' })
    expect(JSON.parse(localStorage.getItem('tsuburu.search') ?? '{}').order).toBe('asc')
  })
})

describe('the language filter on a first launch', () => {
  afterEach(() => vi.unstubAllGlobals())

  /// A fresh launch in the given interface language, with or without a
  /// search preference stored by an earlier one.
  async function launchedIn(locale: string, stored?: string): Promise<typeof preferred> {
    localStorage.clear()
    localStorage.setItem('tsuburu.locale', locale)
    if (stored !== undefined) localStorage.setItem('tsuburu.search', stored)
    vi.resetModules()
    return (await import('./preferences')).preferred
  }

  test('is Korean works for a Korean interface', async () => {
    expect((await launchedIn('ko')).language).toBe('korean')
  })

  test('is Japanese works for a Japanese interface', async () => {
    expect((await launchedIn('ja')).language).toBe('japanese')
  })

  test('is everything for an English interface', async () => {
    expect((await launchedIn('en')).language).toBe('all')
  })

  test('is everything for a browser language the interface does not speak', async () => {
    localStorage.clear()
    vi.stubGlobal('navigator', { languages: ['zh-CN'], language: 'zh-CN' })
    vi.resetModules()
    expect((await import('./preferences')).preferred.language).toBe('all')
  })

  test('follows the browser when no interface language was picked', async () => {
    localStorage.clear()
    vi.stubGlobal('navigator', { languages: ['ko-KR', 'en-US'], language: 'ko-KR' })
    vi.resetModules()
    expect((await import('./preferences')).preferred.language).toBe('korean')
  })

  test('never replaces a language the reader picked', async () => {
    expect((await launchedIn('ko', '{"language":"japanese","kind":"all","order":"default"}')).language)
      .toBe('japanese')
  })

  test('never replaces a reader who picked everything', async () => {
    expect((await launchedIn('ko', '{"language":"all","kind":"all","order":"default"}')).language)
      .toBe('all')
    expect((await launchedIn('ja', '{"language":"all"}')).language).toBe('all')
  })

  test('leaves the kind and the order at their defaults', async () => {
    expect(await launchedIn('ko')).toEqual({ language: 'korean', kind: 'all', order: 'default' })
  })

  test('is the default when what was stored cannot be read', async () => {
    expect((await launchedIn('ko', '')).language).toBe('korean')
    expect((await launchedIn('ko', 'not json')).language).toBe('korean')
    expect((await launchedIn('ko', 'null')).language).toBe('korean')
  })

  test('is the default beside a kind the reader picked', async () => {
    expect(await launchedIn('ko', '{"kind":"manga"}'))
      .toEqual({ language: 'korean', kind: 'manga', order: 'default' })
  })

  test('still follows the interface after only the kind was picked', async () => {
    localStorage.clear()
    localStorage.setItem('tsuburu.locale', 'ko')
    vi.resetModules()
    ;(await import('./preferences')).remember({ kind: 'manga' })
    localStorage.setItem('tsuburu.locale', 'ja')
    vi.resetModules()
    expect((await import('./preferences')).preferred)
      .toEqual({ language: 'japanese', kind: 'manga', order: 'default' })
  })

  test('loses to a shared link that names every language', async () => {
    localStorage.clear()
    localStorage.setItem('tsuburu.locale', 'ko')
    vi.resetModules()
    const router = await import('./router')
    const all = router.parse('#/?language=all')
    expect(all.name === 'search' && all.language).toBe('all')
    const bare = router.parse('#/')
    expect(bare.name === 'search' && bare.language).toBe('korean')
    expect(router.toSearch({ language: 'all' })).toContain('language=all')
    expect(localStorage.getItem('tsuburu.search')).toBeNull()
  })
})
