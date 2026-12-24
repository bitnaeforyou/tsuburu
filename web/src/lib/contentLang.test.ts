/// Work content (titles, recognised lines, keywords) carries `lang` by the
/// script it is written in first and the work's language second, so the
/// stylesheet breaks Korean at spaces and Japanese by its own rules whatever
/// the interface is in. Every fixture is placeholder text, and nothing
/// reaches the network.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { tick } from 'svelte'
import { compile } from 'svelte/compiler'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { cleanup, render } from '@testing-library/svelte'
import type * as api from './api'
import Card from './Card.svelte'
import DialogueHitList from './DialogueHitList.svelte'
import Gallery from '../routes/Gallery.svelte'
import Keyword from '../routes/Keyword.svelte'
import { contentTag, i18n, languageName, languageTag } from './i18n.svelte'

const KOREAN = '친구에게 고백하는 이야기'
const JAPANESE = 'プレースホルダーの題'
const HAN = '東京'
const LATIN = 'placeholder'

/// The works under test, by placeholder id, with the tag each title must be
/// marked with. `null` language is a work hitomi names no language for.
const CASES: {
  id: number
  language: string | null
  title: string
  japaneseTitle: string
  tag: string | null
  japaneseTag: string
  /// What a Latin line of the work is marked with: the work's language.
  workTag: string | null
}[] = [
  { id: 1, language: 'korean', title: LATIN, japaneseTitle: JAPANESE, tag: 'ko', japaneseTag: 'ja', workTag: 'ko' },
  { id: 2, language: 'japanese', title: LATIN, japaneseTitle: JAPANESE, tag: 'ja', japaneseTag: 'ja', workTag: 'ja' },
  { id: 3, language: 'english', title: LATIN, japaneseTitle: JAPANESE, tag: 'en', japaneseTag: 'ja', workTag: 'en' },
  { id: 4, language: null, title: LATIN, japaneseTitle: JAPANESE, tag: null, japaneseTag: 'ja', workTag: null },
  // A Korean work titled in Japanese script, its second title in Hangul.
  { id: 5, language: 'korean', title: JAPANESE, japaneseTitle: KOREAN, tag: 'ja', japaneseTag: 'ko', workTag: 'ko' },
  // Hangul with no language named; a second title in Han alone.
  { id: 6, language: null, title: KOREAN, japaneseTitle: HAN, tag: 'ko', japaneseTag: 'ja', workTag: null },
]
/// A work whose card cannot be looked up, as one hitomi no longer lists.
const UNLISTED = 7
const caseOf = (id: number) => CASES.find((entry) => entry.id === id)

vi.mock('./library.svelte', () => ({
  library: { has: () => false, unavailable: false, load: async () => {}, toggle: async () => {} },
  read: { of: () => null, load: async () => {}, note: () => {} },
  downloaded: { of: () => null, load: async () => {}, note: () => {}, forget: () => {} },
}))
vi.mock('./cards.svelte', () => ({
  card: async (id: number) => {
    const work = caseOf(id)
    if (!work) throw new Error('not listed')
    return {
      id,
      title: work.title,
      kind: null,
      language: work.language,
      pages: 1,
      artists: [],
      groups: [],
      tags: [],
      thumbnail: null,
    }
  },
  forget: () => {},
}))
vi.mock('./api', async (importOriginal) => {
  const original = await importOriginal<typeof api>()
  return {
    ...original,
    gallery: async (id: number): Promise<api.Gallery> => ({
      id,
      title: caseOf(id)?.title ?? null,
      japanese_title: caseOf(id)?.japaneseTitle ?? null,
      kind: null,
      language: caseOf(id)?.language ?? null,
      date: null,
      tags: [],
      artists: [],
      groups: [],
      characters: [],
      series: [],
      pages: [],
    }),
    keywords: async (id: number) => ({
      id,
      words: [KOREAN, JAPANESE, HAN, LATIN].map((word) => ({ word, score: 1 })),
    }),
    nearWorks: async () => [
      { id: 1, score: 1, shared: ['친구에게', '고백하는'] },
      { id: 2, score: 1, shared: [HAN] },
    ],
  }
})

beforeEach(() => {
  // Whatever else a screen asks for fails here rather than leaving the test.
  vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('no network in tests'))))
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal(
    'IntersectionObserver',
    class {
      observe() {}
      disconnect() {}
    },
  )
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

  test('reads a name in any case', () => {
    expect(languageTag('Korean')).toBe('ko')
    expect(languageTag('JAPANESE')).toBe('ja')
  })

  test('says nothing for a missing or unknown language', () => {
    expect(languageTag(null)).toBeUndefined()
    expect(languageTag(undefined)).toBeUndefined()
    expect(languageTag('')).toBeUndefined()
    expect(languageTag('klingon')).toBeUndefined()
  })

  test('never answers with what the table inherits', () => {
    for (const name of ['constructor', 'toString', '__proto__', 'hasOwnProperty']) {
      expect(languageTag(name)).toBeUndefined()
      expect(languageName(name)).toBe(name)
    }
  })
})

describe('contentTag', () => {
  test('goes by Hangul or kana before the work language', () => {
    expect(contentTag(KOREAN, 'japanese')).toBe('ko')
    expect(contentTag(KOREAN, 'english')).toBe('ko')
    expect(contentTag(JAPANESE, 'korean')).toBe('ja')
    expect(contentTag('カタカナ', null)).toBe('ja')
    expect(contentTag('ひらがな')).toBe('ja')
  })

  test('takes Hangul over kana in one string', () => {
    expect(contentTag(`${JAPANESE} ${KOREAN}`, 'japanese')).toBe('ko')
  })

  test('falls back to the work language for Han and Latin', () => {
    expect(contentTag(HAN, 'korean')).toBe('ko')
    expect(contentTag(HAN, 'chinese')).toBe('zh')
    expect(contentTag(LATIN, 'english')).toBe('en')
  })

  test('says nothing when neither the script nor a language does', () => {
    expect(contentTag(LATIN)).toBeUndefined()
    expect(contentTag(HAN, null)).toBeUndefined()
    expect(contentTag(null, undefined)).toBeUndefined()
    expect(contentTag('', 'klingon')).toBeUndefined()
  })
})

const contentLangOf = (element: Element | null) => {
  expect(element?.classList.contains('content-lang')).toBe(true)
  return langOf(element)
}

describe.each(['en', 'ko', 'ja'] as const)('under the %s interface', (locale) => {
  beforeEach(() => i18n.set(locale))

  test.each(CASES)('the card title of work $id', ({ id, language, title, tag }) => {
    const screen = render(Card, {
      id,
      preset: { id, title, language, kind: null, pages: 1, thumbnail_hash: 'placeholder' },
    })
    expect(contentLangOf(screen.container.querySelector('.title'))).toBe(tag)
  })

  test.each(CASES)('a dialogue hit of work $id', async ({ id, tag, workTag }) => {
    const screen = render(DialogueHitList, {
      hits: [{ gallery_id: id, page: 0, score: 1, exact: true, snippet: [LATIN] }],
    })
    await settle()
    expect(contentLangOf(screen.container.querySelector('.title'))).toBe(tag)
    expect(contentLangOf(screen.container.querySelector('q'))).toBe(workTag)
  })

  test('a Korean line of a work with no language named', async () => {
    const screen = render(DialogueHitList, {
      hits: [{ gallery_id: 4, page: 0, score: 1, exact: true, snippet: [KOREAN] }],
    })
    await settle()
    expect(contentLangOf(screen.container.querySelector('q'))).toBe('ko')
  })

  test('a Korean line of a work whose card cannot be looked up', async () => {
    const screen = render(DialogueHitList, {
      hits: [{ gallery_id: UNLISTED, page: 0, score: 1, exact: true, snippet: [KOREAN, KOREAN] }],
    })
    await settle()
    expect(contentLangOf(screen.container.querySelector('.title'))).toBeNull()
    expect(contentLangOf(screen.container.querySelector('q'))).toBe('ko')
  })

  test.each(CASES)('the gallery titles of work $id', async ({ id, tag, japaneseTag }) => {
    const screen = render(Gallery, { id })
    await settle()
    expect(contentLangOf(screen.container.querySelector('h1.title'))).toBe(tag)
    expect(contentLangOf(screen.container.querySelector('.other'))).toBe(japaneseTag)
  })

  test.each(CASES)('the reader bar title of work $id', async ({ id, tag }) => {
    const screen = render(Gallery, { id, startPage: 0 })
    await settle()
    expect(contentLangOf(screen.container.querySelector('header h1'))).toBe(tag)
  })

  // Script first, then the language of the work on screen, so Han and Latin
  // words take the work's tag.
  test.each([
    { id: 2, words: ['ko', 'ja', 'ja', 'ja'], shared: ['ko', 'ja'] },
    { id: 3, words: ['ko', 'ja', 'en', 'en'], shared: ['ko', 'en'] },
    { id: 4, words: ['ko', 'ja', null, null], shared: ['ko', null] },
  ])('the keywords and the words near works share on work $id', async ({ id, words, shared }) => {
    const screen = render(Gallery, { id })
    await settle()
    const chips = [...screen.container.querySelectorAll('.keywords a')]
    expect(chips.map(contentLangOf)).toEqual(words)
    const lines = [...screen.container.querySelectorAll('.near .shared')]
    expect(lines.map(contentLangOf)).toEqual(shared)
  })


  test.each([
    { word: KOREAN, tag: 'ko' },
    { word: JAPANESE, tag: 'ja' },
    { word: LATIN, tag: null },
  ])('the keyword heading in $tag', async ({ word, tag }) => {
    const screen = render(Keyword, { word })
    await settle()
    expect(contentLangOf(screen.container.querySelector('main h1'))).toBe(tag)
  })
})

// jsdom lays nothing out, so the rule itself is read from the compiled
// component: without it a long Hangul chip under keep-all is as wide as
// the whole word and can push the row past a phone's width.
test('a keyword chip can break anywhere', () => {
  const source = readFileSync(join(process.cwd(), 'src', 'routes', 'Gallery.svelte'), 'utf8')
  const { css } = compile(source, { filename: 'Gallery.svelte', css: 'external' })
  const chip = css?.code.match(/\.keywords(?:\.svelte-[\w-]+)? a(?::where\(\.svelte-[\w-]+\))?\s*\{([^}]*)\}/)
  expect(chip?.[1]).toMatch(/overflow-wrap:\s*anywhere/)
})
