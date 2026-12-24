/// A work's title and recognised lines carry the work's own language as
/// `lang`, so the stylesheet breaks Korean at spaces and Japanese by its own
/// rules whatever the interface is in. Every fixture is placeholder text, and
/// nothing reaches the network.

import { tick } from 'svelte'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { cleanup, render } from '@testing-library/svelte'
import type * as api from './api'
import Card from './Card.svelte'
import DialogueHitList from './DialogueHitList.svelte'
import Gallery from '../routes/Gallery.svelte'
import { i18n, languageTag } from './i18n.svelte'

/// The work languages under test, by placeholder id, with the tag each must
/// be marked with. `null` is a work hitomi names no language for.
const CASES: { id: number; language: string | null; tag: string | null }[] = [
  { id: 1, language: 'korean', tag: 'ko' },
  { id: 2, language: 'japanese', tag: 'ja' },
  { id: 3, language: 'english', tag: 'en' },
  { id: 4, language: null, tag: null },
]
const languageOf = (id: number) => CASES.find((entry) => entry.id === id)?.language ?? null

vi.mock('./library.svelte', () => ({
  library: { has: () => false, unavailable: false, load: async () => {}, toggle: async () => {} },
  read: { of: () => null, load: async () => {}, note: () => {} },
  downloaded: { of: () => null, load: async () => {}, note: () => {}, forget: () => {} },
}))
vi.mock('./cards.svelte', () => ({
  card: async (id: number) => ({
    id,
    title: 'placeholder',
    kind: null,
    language: languageOf(id),
    pages: 1,
    artists: [],
    groups: [],
    tags: [],
    thumbnail: null,
  }),
  forget: () => {},
}))
vi.mock('./api', async (importOriginal) => {
  const original = await importOriginal<typeof api>()
  return {
    ...original,
    gallery: async (id: number): Promise<api.Gallery> => ({
      id,
      title: 'placeholder',
      japanese_title: 'プレースホルダー',
      kind: null,
      language: languageOf(id),
      date: null,
      tags: [],
      artists: [],
      groups: [],
      characters: [],
      series: [],
      pages: [],
    }),
  }
})

beforeEach(() => {
  // Whatever else a screen asks for fails here rather than leaving the test.
  vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('no network in tests'))))
  vi.stubGlobal('scrollTo', vi.fn())
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  i18n.set('en')
})

async function settle() {
  for (let i = 0; i < 8; i++) {
    await Promise.resolve()
    await tick()
  }
}

const langOf = (element: Element | null) => {
  expect(element).not.toBeNull()
  return element!.getAttribute('lang')
}

describe('languageTag', () => {
  test('maps hitomi language names to BCP 47 tags', () => {
    expect(languageTag('korean')).toBe('ko')
    expect(languageTag('japanese')).toBe('ja')
    expect(languageTag('english')).toBe('en')
    expect(languageTag('chinese')).toBe('zh')
  })

  test('says nothing for a missing or unknown language', () => {
    expect(languageTag(null)).toBeUndefined()
    expect(languageTag(undefined)).toBeUndefined()
    expect(languageTag('')).toBeUndefined()
    expect(languageTag('klingon')).toBeUndefined()
  })
})

describe.each(['en', 'ko', 'ja'] as const)('under the %s interface', (locale) => {
  beforeEach(() => i18n.set(locale))

  test.each(CASES)('a card title of a $language work', ({ id, language, tag }) => {
    const screen = render(Card, {
      id,
      preset: { id, title: 'placeholder', language, kind: null, pages: 1, thumbnail_hash: 'placeholder' },
    })
    expect(langOf(screen.container.querySelector('.title'))).toBe(tag)
  })

  test.each(CASES)('a dialogue hit of a $language work', async ({ id, tag }) => {
    const screen = render(DialogueHitList, {
      hits: [{ gallery_id: id, page: 0, score: 1, exact: true, snippet: ['placeholder'] }],
    })
    await settle()
    expect(langOf(screen.container.querySelector('.title'))).toBe(tag)
    expect(langOf(screen.container.querySelector('q'))).toBe(tag)
  })

  test.each(CASES)('the gallery titles of a $language work', async ({ id, tag }) => {
    const screen = render(Gallery, { id })
    await settle()
    expect(langOf(screen.container.querySelector('h1.title'))).toBe(tag)
    expect(langOf(screen.container.querySelector('.other'))).toBe('ja')
  })

  test.each(CASES)('the reader bar title of a $language work', async ({ id, tag }) => {
    const screen = render(Gallery, { id, startPage: 0 })
    await settle()
    expect(langOf(screen.container.querySelector('header h1'))).toBe(tag)
  })
})
