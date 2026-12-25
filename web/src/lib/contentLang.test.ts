/// Work content (titles, recognised lines, keywords) carries `lang` by the
/// script it is written in first and the work's language second, so the
/// stylesheet breaks Korean at spaces and Japanese by its own rules whatever
/// the interface is in. Every fixture is placeholder text, and nothing
/// reaches the network.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { tick } from 'svelte'
import { compile } from 'svelte/compiler'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { cleanup, render } from '@testing-library/svelte'
import type * as api from './api'
import Card from './Card.svelte'
import DialogueHitList from './DialogueHitList.svelte'
import Gallery from '../routes/Gallery.svelte'
import Keyword from '../routes/Keyword.svelte'
import Terms from './Terms.svelte'
import { contentTag, i18n, languageName, languageTag, t, tAround } from './i18n.svelte'

const KOREAN = '자리표시 제목'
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
/// A Korean work hitomi lists with no title yet, shown as `#8`.
const UNTITLED = 8
const caseOf = (id: number) => CASES.find((entry) => entry.id === id)

vi.mock('./library.svelte', () => ({
  library: { has: () => false, unavailable: false, load: async () => {}, toggle: async () => {} },
  read: { of: () => null, load: async () => {}, note: () => {} },
  downloaded: { of: () => null, load: async () => {}, note: () => {}, forget: () => {} },
}))
vi.mock('./cards.svelte', () => ({
  peek: () => null,
  card: async (id: number) => {
    const work = caseOf(id)
    if (!work && id !== UNTITLED) throw new Error('not listed')
    return {
      id,
      title: work?.title ?? null,
      kind: null,
      language: work ? work.language : 'korean',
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
      language: id === UNTITLED ? 'korean' : (caseOf(id)?.language ?? null),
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
      { id: 1, score: 1, shared: ['자리표시', '제목'] },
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

  test('says nothing for missing text, whatever the work language', () => {
    expect(contentTag(null, 'korean')).toBeUndefined()
    expect(contentTag(undefined, 'japanese')).toBeUndefined()
    expect(contentTag('', 'korean')).toBeUndefined()
  })
})

describe.each(['en', 'ko', 'ja'] as const)('tAround under the %s interface', (locale) => {
  beforeEach(() => i18n.set(locale))

  test('splits a message around one value and fills the rest', () => {
    const [before, after] = tAround('search.noResultsFor', 'query', { query: KOREAN })
    expect(`${before}${KOREAN}${after}`).toBe(t('search.noResultsFor', { query: KOREAN }))
    expect(before + after).not.toContain('{')
  })

  test('keeps the whole message before a value it does not have', () => {
    expect(tAround('search.noResults', 'query', { query: KOREAN })).toEqual([t('search.noResults'), ''])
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

  // `#8` stands in for a title; it is the interface's, not the work's.
  test('the placeholder title of a work with no title yet', async () => {
    const card = render(Card, {
      id: UNTITLED,
      preset: { id: UNTITLED, title: null, language: 'korean', kind: null, pages: 1, thumbnail_hash: 'placeholder' },
    })
    await settle()
    expect(card.container.querySelector('.title')?.textContent).toBe(`#${UNTITLED}`)
    expect(contentLangOf(card.container.querySelector('.title'))).toBeNull()
    cleanup()

    const hit = render(DialogueHitList, {
      hits: [{ gallery_id: UNTITLED, page: 0, score: 1, exact: true, snippet: [LATIN] }],
    })
    await settle()
    expect(contentLangOf(hit.container.querySelector('.title'))).toBeNull()
    cleanup()

    const page = render(Gallery, { id: UNTITLED })
    await settle()
    expect(page.container.querySelector('h1.title')?.textContent).toBe(`#${UNTITLED}`)
    expect(contentLangOf(page.container.querySelector('h1.title'))).toBeNull()
    cleanup()

    const reading = render(Gallery, { id: UNTITLED, startPage: 0 })
    await settle()
    expect(contentLangOf(reading.container.querySelector('header h1'))).toBeNull()
  })

  // As the card says it: in the interface language, not as hitomi names it.
  test('the language in a dialogue hit meta line', async () => {
    const screen = render(DialogueHitList, {
      hits: [{ gallery_id: 1, page: 0, score: 1, exact: true, snippet: [LATIN] }],
    })
    await settle()
    const meta = screen.container.querySelector('.meta')?.textContent ?? ''
    expect(meta).toContain(languageName('korean'))
    if (locale !== 'en') expect(meta).not.toContain('korean')
  })

  test('what was typed in a search term chip', () => {
    const screen = render(Terms, {
      terms: [
        { input: KOREAN, used: 'female:placeholder', alternatives: [], translated: true, excluded: false },
        { input: LATIN, used: LATIN, alternatives: [], translated: true, excluded: false },
      ],
      onpick: () => {},
    })
    const typed = [...screen.container.querySelectorAll('.chip > .content-lang')]
    expect(typed.map((element) => element.textContent)).toEqual([KOREAN, LATIN])
    expect(typed.map(langOf)).toEqual(['ko', null])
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

  test('the reader bar back and save words stay in the buttons', async () => {
    const screen = render(Gallery, { id: 1, startPage: 0 })
    await settle()
    const words = [...screen.container.querySelectorAll('header button .word')].map((word) => word.textContent)
    expect(words).toEqual([t('gallery.back'), t('gallery.save')])
    expect(screen.getByRole('button', { name: `← ${t('gallery.back')}` })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: `☆ ${t('gallery.save')}` })).toBeInTheDocument()
    const tips = [...screen.container.querySelectorAll('header > button')].map((button) => button.getAttribute('title'))
    expect(tips).toEqual([t('gallery.back'), t('gallery.save'), t('gallery.info')])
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

/// The compiled declarations of every rule for one selector in a
/// component's stylesheet, media queries included.
function compiledRule(file: string, selector: RegExp): string {
  return rulesIn(compiledCss(file), selector)
}

/// The same, but only from the rules inside `@media <query>` blocks.
function compiledRuleWithin(file: string, query: string, selector: RegExp): string {
  return mediaBodies(compiledCss(file), query)
    .map((body) => rulesIn(body, selector))
    .join(';')
}

/// The same, but only from the rules outside every `@media` block.
function compiledRuleOutsideMedia(file: string, selector: RegExp): string {
  let css = compiledCss(file)
  for (const query of new Set([...css.matchAll(/@media ([^{]+?)\s*\{/g)].map((found) => found[1]))) {
    for (const body of mediaBodies(css, query)) css = css.replace(body, '')
  }
  return rulesIn(css, selector)
}

function compiledCss(file: string): string {
  const source = readFileSync(new URL(file, import.meta.url), 'utf8')
  return compile(source, { filename: file, css: 'external' }).css?.code ?? ''
}

function rulesIn(css: string, selector: RegExp): string {
  // A selector may share its rule with others in a list (`a, b { ... }`).
  const rules = css.matchAll(new RegExp(`(?:^|[\\s{};,])${selector.source}\\s*(?:,[^{}]*)?\\{([^}]*)\\}`, 'g'))
  return [...rules].map((rule) => rule[1]).join(';')
}

/// The bodies of every `@media <query> { ... }` block, found by counting
/// braces, since a block holds rules of its own.
function mediaBodies(css: string, query: string): string[] {
  const bodies: string[] = []
  const opening = `@media ${query}`
  for (let at = css.indexOf(opening); at !== -1; at = css.indexOf(opening, at + 1)) {
    const start = css.indexOf('{', at) + 1
    let depth = 1
    let end = start
    while (depth > 0 && end < css.length) {
      if (css[end] === '{') depth += 1
      else if (css[end] === '}') depth -= 1
      end += 1
    }
    bodies.push(css.slice(start, end - 1))
  }
  return bodies
}

// jsdom lays nothing out, so the rule itself is read from the compiled
// component: without it a long Hangul chip under keep-all is as wide as
// the whole word and can push the row past a phone's width. `anywhere`
// needs Safari 15.4; `min-width: 0` lets the chip shrink before that.
test('a keyword chip can break anywhere', () => {
  const chip = compiledRule(
    '../routes/Gallery.svelte',
    /\.keywords(?:\.svelte-[\w-]+)? a(?::where\(\.svelte-[\w-]+\))?/,
  )
  expect(chip).toMatch(/overflow-wrap:\s*anywhere/)
  expect(chip).toMatch(/min-width:\s*0/)
})

test('the search count line can shrink to the row', () => {
  expect(compiledRule('../routes/Search.svelte', /\.count(?:\.svelte-[\w-]+)?/)).toMatch(/min-width:\s*0/)
})

// Measured in headless Chromium: on a phone the bar's controls shrank,
// wrapped to two lines and stuck out of it. They keep one line, the title
// gives up the room, and on a phone the reader bar says back and save by
// the arrow and the star alone.
test('the reader bar keeps its controls on one line', () => {
  const file = '../routes/Gallery.svelte'
  const phone = '(max-width: 640px), (max-width: 40em)'
  expect(compiledRule(file, /\.counter(?:\.svelte-[\w-]+)?/)).toMatch(/flex-shrink:\s*0[\s\S]*white-space:\s*nowrap/)
  const word = /header\.reading(?:\.svelte-[\w-]+)? \.word(?::where\(\.svelte-[\w-]+\))?/
  expect(compiledRuleWithin(file, phone, word)).toMatch(/clip-path:\s*inset\(50%\)/)
  expect(compiledRuleOutsideMedia(file, word)).not.toMatch(/clip-path/)
})

// At a 24px default font the desktop bar in Japanese, with a saved work and
// `1000 / 1200`, was about 736px wide: the words and the language picker go
// by the width in em as well as in px.
test('the reader bar drops its words and the language picker by font size too', () => {
  const file = '../routes/Gallery.svelte'
  const narrow = '(max-width: 640px), (max-width: 40em)'
  expect(compiledRuleWithin(file, narrow, /header(?:\.svelte-[\w-]+)? \.locale/)).toMatch(/display:\s*none/)
  expect(compiledRule(file, /header(?:\.svelte-[\w-]+)? \.locale/)).toBe(
    compiledRuleWithin(file, narrow, /header(?:\.svelte-[\w-]+)? \.locale/),
  )
})

// The owner's rule: 44px targets at every width, a phone held sideways and
// a tablet included, not only under the phone breakpoint.
test('the reader bar buttons are 44px targets at every width', () => {
  const button = compiledRuleOutsideMedia(
    '../routes/Gallery.svelte',
    /header\.reading(?:\.svelte-[\w-]+)? > button(?::where\(\.svelte-[\w-]+\))?/,
  )
  expect(button).toMatch(/min-inline-size:\s*max\(2\.75rem, 44px\)/)
  expect(button).toMatch(/min-block-size:\s*max\(2\.75rem, 44px\)/)
})

// At a 24px default font, three 2.75rem buttons and `1000 / 1200` were wider
// than 320px with a title of no width. Where the bar is narrow for its text
// the gaps and the counter give way, and the buttons keep 44px.
test('the reader bar gives way to a large default font before it overflows', () => {
  const file = '../routes/Gallery.svelte'
  const narrow = '(max-width: 18em)'
  const reading = /header\.reading(?:\.svelte-[\w-]+)?/
  expect(compiledRuleWithin(file, narrow, reading)).toMatch(/gap:\s*0\.25rem/)
  const button = compiledRuleWithin(file, narrow, /header\.reading(?:\.svelte-[\w-]+)? > button(?::where\(\.svelte-[\w-]+\))?/)
  expect(button).toMatch(/min-inline-size:\s*44px/)
  expect(button).toMatch(/min-block-size:\s*44px/)
  expect(compiledRuleWithin(file, narrow, /header\.reading(?:\.svelte-[\w-]+)? \.counter(?::where\(\.svelte-[\w-]+\))?/)).toMatch(
    /font-size:\s*var\(--text-xs\)/,
  )
})

// A page count in the thousands at 320px, or a larger default font size,
// left no room even with a title of no width: the info button gives way
// next, never below a 44px target. The button is a flex container, which
// gives a bare text child no ellipsis, so the word has a span of its own.
test('the reader bar info button gives way after the title', () => {
  const file = '../routes/Gallery.svelte'
  const info = compiledRule(file, /header(?:\.svelte-[\w-]+)? > button\.info(?::where\(\.svelte-[\w-]+\))?/)
  expect(info).toMatch(/flex-shrink:\s*1/)
  expect(info).toMatch(/min-inline-size:\s*max\(2\.75rem, 44px\)/)
  const label = compiledRule(
    file,
    /header(?:\.svelte-[\w-]+)? > button\.info(?::where\(\.svelte-[\w-]+\))? \.label(?::where\(\.svelte-[\w-]+\))?/,
  )
  expect(label).toMatch(/min-width:\s*0/)
  expect(label).toMatch(/overflow:\s*hidden/)
  expect(label).toMatch(/text-overflow:\s*ellipsis/)
  expect(readFileSync(new URL(file, import.meta.url), 'utf8')).toMatch(
    /title=\{t\('gallery\.info'\)\}><span class="label">\{t\('gallery\.info'\)\}<\/span><\/button>/,
  )
})

// At 320px under 200% text zoom a four-digit counter on both sides was the
// one thing left that could not give way, and the bar scrolled by about
// 10px. `keepMarking` marks it only then, and the mark takes it to the
// badge size.
test('the reader bar counter takes the badge size when the bar would scroll', () => {
  const tight = compiledRule('../routes/Gallery.svelte', /\.counter(?:\.svelte-[\w-]+)?\.tight/)
  expect(tight).toMatch(/font-size:\s*var\(--text-xs\)/)
})

// At a 20 or 24px default font on a 320 or 360px phone, both words and the
// scrubber's minimum were wider than the screen and the page scrolled
// sideways. Where the row is narrow for its text the arrows speak alone.
test('the page-turn row goes to its arrows before it overflows', () => {
  const file = './ReaderBar.svelte'
  const narrow = '(max-width: 18em)'
  const word = /\.turn(?:\.svelte-[\w-]+)? \.word(?::where\(\.svelte-[\w-]+\))?/
  expect(compiledRuleWithin(file, narrow, word)).toMatch(/clip-path:\s*inset\(50%\)/)
  expect(compiledRuleOutsideMedia(file, word)).not.toMatch(/clip-path/)
  const button = /\.turn(?:\.svelte-[\w-]+)? button(?::where\(\.svelte-[\w-]+\))?/
  expect(compiledRuleWithin(file, narrow, button)).toMatch(/min-inline-size:\s*max\(44px,/)
  const group = /\.group(?:\.svelte-[\w-]+)? button(?::where\(\.svelte-[\w-]+\))?/
  expect(compiledRuleWithin(file, narrow, group)).toMatch(/min-inline-size:\s*44px/)
})

// Android WebView text zoom enlarges glyphs but leaves rem lengths and the
// `em` of a media query at 16px, so the 18em block never applies there: by
// arithmetic the English row was about 389px at 200% on a 360px phone. The
// words give way on their own, the arrow stays whole, and the word is still
// the button's name.
test('the page-turn words shrink before the row scrolls, whatever the text size', () => {
  const file = './ReaderBar.svelte'
  const button = compiledRuleOutsideMedia(file, /\.turn(?:\.svelte-[\w-]+)? button(?::where\(\.svelte-[\w-]+\))?/)
  expect(button).toMatch(/display:\s*inline-flex/)
  expect(button).toMatch(/flex:\s*0 1 auto/)
  expect(button).toMatch(/min-inline-size:\s*calc\(1\.25em \+ 2 \* var\(--pad\) \+ 2px\)/)
  const word = compiledRuleOutsideMedia(file, /\.turn(?:\.svelte-[\w-]+)? \.word(?::where\(\.svelte-[\w-]+\))?/)
  expect(word).toMatch(/min-width:\s*0/)
  expect(word).toMatch(/overflow:\s*hidden/)
  expect(word).toMatch(/text-overflow:\s*ellipsis/)
  expect(compiledRuleOutsideMedia(file, /\.turn(?:\.svelte-[\w-]+)? \.arrow(?::where\(\.svelte-[\w-]+\))?/)).toMatch(/flex:\s*none/)
})

// The same text zoom on a phone held sideways or a tablet, where the top
// bar shows its words: they give way after the title, never the arrow or
// the star.
test('the reader top bar words shrink before the bar scrolls, whatever the text size', () => {
  const file = '../routes/Gallery.svelte'
  const button = compiledRuleOutsideMedia(file, /header\.reading(?:\.svelte-[\w-]+)? > button(?::where\(\.svelte-[\w-]+\))?/)
  expect(button).toMatch(/display:\s*inline-flex/)
  expect(button).toMatch(/flex-shrink:\s*1/)
  const word = compiledRuleOutsideMedia(file, /header\.reading(?:\.svelte-[\w-]+)? \.word(?::where\(\.svelte-[\w-]+\))?/)
  expect(word).toMatch(/min-width:\s*0/)
  expect(word).toMatch(/overflow:\s*hidden/)
  expect(word).toMatch(/text-overflow:\s*ellipsis/)
})

// Measured at 200% text zoom on a 360px phone: the three layout buttons,
// whole words in Japanese, were 400px wide in one row, and the top bar
// buttons 69px tall in a 54px bar. The choices wrap to a second row when
// they must, and the bar buttons take their height from the 44px floor.
test('the layout choices and the top bar buttons hold at 200% text zoom', () => {
  const group = compiledRuleOutsideMedia('./ReaderBar.svelte', /\.group(?:\.svelte-[\w-]+)?/)
  expect(group).toMatch(/flex-wrap:\s*wrap/)
  expect(group).toMatch(/max-inline-size:\s*100%/)
  const button = compiledRuleOutsideMedia(
    '../routes/Gallery.svelte',
    /header\.reading(?:\.svelte-[\w-]+)? > button(?::where\(\.svelte-[\w-]+\))?/,
  )
  expect(button).toMatch(/padding-block:\s*0/)
  expect(button).toMatch(/line-height:\s*1\.2/)
})

// On two rows the joined edges (a -1px margin) and the end corners of the
// segmented look no longer lined up. `keepMarking` marks the group once it
// wraps, and every choice then stands on its own.
test('the layout choices stand apart once they wrap', () => {
  const file = './ReaderBar.svelte'
  const group = compiledRule(file, /\.group(?:\.svelte-[\w-]+)?\.wrapped/)
  expect(group).toMatch(/gap:\s*0\.25rem/)
  const button = compiledRule(file, /\.group(?:\.svelte-[\w-]+)?\.wrapped button(?::where\(\.svelte-[\w-]+\))?/)
  expect(button).toMatch(/margin-inline-start:\s*0/)
  expect(button).toMatch(/border-radius:\s*var\(--radius\)/)
})

// The owner's rule: what a thumb presses in the reader is a 44px target, on
// a phone held sideways and on a tablet too, which a coarse pointer names.
test('the page-turn and layout buttons are 44px targets wherever they are touched', () => {
  const file = './ReaderBar.svelte'
  const touched = '(max-width: 640px), (pointer: coarse)'
  for (const selector of [
    /\.turn(?:\.svelte-[\w-]+)? button(?::where\(\.svelte-[\w-]+\))?/,
    /\.group(?:\.svelte-[\w-]+)? button(?::where\(\.svelte-[\w-]+\))?/,
    /\.wide(?:\.svelte-[\w-]+)?/,
  ]) {
    const rule = compiledRuleWithin(file, touched, selector)
    expect(rule).toMatch(/min-inline-size:\s*max\(2\.75rem, 44px/)
    expect(rule).toMatch(/min-block-size:\s*max\(2\.75rem, 44px\)/)
  }
})

// The fold's two selects were about 36px tall on a phone; they are pressed
// with the same thumb as the buttons beside them.
test('the fold\'s selects are 44px targets wherever they are touched', () => {
  const rule = compiledRuleWithin('./ReaderBar.svelte', '(max-width: 640px), (pointer: coarse)', /select(?:\.svelte-[\w-]+)?/)
  expect(rule).toMatch(/min-inline-size:\s*max\(2\.75rem, 44px\)/)
  expect(rule).toMatch(/min-block-size:\s*max\(2\.75rem, 44px\)/)
})

// Under a 12px default font a 3.4rem bar is 40.8px, and its 44px buttons
// stuck out above and below it. The bar, and what sticks below it, keep
// room for them.
test('the sticky header is never shorter than its 44px buttons', () => {
  const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', 'app.css'), 'utf8')
  const heights = [...css.matchAll(/--chrome:\s*([^;]+);/g)].map((found) => found[1])
  expect(heights).toEqual(['max(4rem, calc(44px + 0.5rem))', 'max(3.4rem, calc(44px + 0.5rem))'])
})

// While the clear runs both answers are `aria-disabled`, but the app-wide
// hover and press rules for enabled buttons still drew them as live.
test('the History answers take no pointer while the clear runs', () => {
  expect(
    compiledRule('../routes/History.svelte', /\.choices(?:\.svelte-[\w-]+)? \[aria-disabled='true'\](?::where\(\.svelte-[\w-]+\))?/),
  ).toMatch(/pointer-events:\s*none/)
})

test('a Settings tag chip and its text can shrink to the panel', () => {
  const file = '../routes/Settings.svelte'
  expect(compiledRule(file, /\.chips(?:\.svelte-[\w-]+)? li(?::where\(\.svelte-[\w-]+\))?/)).toMatch(/min-width:\s*0/)
  expect(compiledRule(file, /\.chips(?:\.svelte-[\w-]+)? li(?::where\(\.svelte-[\w-]+\))? > span(?::where\(\.svelte-[\w-]+\))?/)).toMatch(/min-width:\s*0/)
})

test('a Settings tag chip keeps its remove button whole', () => {
  expect(
    compiledRule('../routes/Settings.svelte', /\.chips(?:\.svelte-[\w-]+)? \.drop(?::where\(\.svelte-[\w-]+\))?/),
  ).toMatch(/flex:\s*none/)
})

test('a search term chip can shrink to the row', () => {
  expect(compiledRule('./Terms.svelte', /\.chip(?:\.svelte-[\w-]+)?/)).toMatch(/min-width:\s*0/)
})
