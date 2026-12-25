import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { i18n, kindName, languageName, namespaced, t } from './i18n.svelte'
import { STORED_LOCALE } from './locale'

describe('the name of a kind of work', () => {
  beforeEach(() => i18n.set('en'))

  test('is the translation when there is one', () => {
    expect(kindName('manga')).toBe('Manga')
  })

  test('is the kind as hitomi wrote it when there is none', () => {
    expect(kindName('anthology')).toBe('anthology')
  })
})

describe('the name of a language', () => {
  beforeEach(() => i18n.set('en'))

  test('is said in the interface language', () => {
    expect(languageName('korean')).toBe('Korean')
    i18n.set('ko')
    expect(languageName('korean')).toBe('한국어')
  })

  test('covers every language hitomi lists, not only the filter ones', () => {
    expect(languageName('french')).toBe('French')
    expect(languageName('vietnamese')).toBe('Vietnamese')
    i18n.set('ko')
    expect(languageName('german')).toBe('독일어')
    i18n.set('ja')
    expect(languageName('french')).toBe('フランス語')
  })

  test('is the language as hitomi wrote it when nothing knows it', () => {
    expect(languageName('klingon')).toBe('klingon')
  })

  test('is the language as hitomi wrote it where the platform cannot name languages', () => {
    const real = Intl.DisplayNames
    // The guard stays while no Android WebView minimum is named; iOS before
    // 14.5 had no Intl.DisplayNames.
    Object.defineProperty(Intl, 'DisplayNames', { value: undefined, configurable: true })
    try {
      expect(languageName('french')).toBe('french')
      expect(languageName('korean')).toBe('Korean')
    } finally {
      Object.defineProperty(Intl, 'DisplayNames', { value: real, configurable: true })
    }
  })
})

describe('a namespaced word as the suggestion list shows it', () => {
  beforeEach(() => i18n.set('ko'))

  test('says the namespace in the interface language', () => {
    expect(namespaced('female:안경')).toBe('여성:안경')
    expect(namespaced('artist:someone')).toBe('작가:someone')
  })

  test('leaves a bare word and an unknown namespace alone', () => {
    expect(namespaced('안경')).toBe('안경')
    expect(namespaced('other:word')).toBe('other:word')
  })

  test('is what was written in English', () => {
    i18n.set('en')
    expect(namespaced('female:glasses')).toBe('female:glasses')
  })
})

describe('a count in English', () => {
  beforeEach(() => i18n.set('en'))

  test('is singular for one', () => {
    expect(t('common.pages', { n: 1 })).toBe('1 page')
    expect(t('common.pages', { n: '1' })).toBe('1 page')
    expect(t('artist.works', { n: 1 })).toBe('1 work')
    expect(t('search.results', { n: 1 })).toBe('1 result')
  })

  test('is plural for any other number, formatted or not', () => {
    expect(t('common.pages', { n: 0 })).toBe('0 pages')
    expect(t('common.pages', { n: 2 })).toBe('2 pages')
    expect(t('artist.works', { n: '1,001' })).toBe('1,001 works')
  })

  test('is read from the value that counts, when that is not n', () => {
    expect(t('card.downloadedPart', { have: 0, pages: 1 })).toBe('0 of 1 page downloaded')
    expect(t('card.downloadedPart', { have: 1, pages: 2 })).toBe('1 of 2 pages downloaded')
  })

  test('is the same form for every number in a language with no singular', () => {
    i18n.set('ko')
    expect(t('common.pages', { n: 1 })).toBe('1쪽')
    expect(t('common.pages', { n: 2 })).toBe('2쪽')
  })

  test('is singular for one in every counted message', () => {
    expect(t('copy.allDone', { n: 1 })).toBe('Copied 1 number')
    expect(t('downloads.works', { n: 1 })).toBe('1 work')
    expect(t('downloads.deleteMany', { n: 1, size: '2 MB' })).toBe(
      'Delete 1 download (2 MB)? Its pages are removed from this device.',
    )
    expect(t('dialogue.importQueued', { found: 1, added: 1 })).toBe(
      '1 id found, 1 queued ahead of everything else.',
    )
    expect(t('dialogue.artifactStarted', { chunks: 1, directory: 'out' })).toBe(
      'Importing 1 chunk from out',
    )
    expect(t('dialogue.exported', { files: 1, directory: 'out' })).toBe('1 file written to out')
    expect(t('dialogue.exportedHere', { files: 1 })).toMatch(/^1 file is ready\. Share it /)
    expect(t('backup.restoredSome', { n: 1, failed: 1 })).toMatch(/^Put 1 thing back\. /)
  })

  test('reads right at one for a second count too', () => {
    const one = { added: 1, skipped: 1, works: 1, artists: 1, read: 1, n: 1, failed: 1 }
    for (const key of [
      'dialogue.imported',
      'backup.saved',
      'backup.sent',
      'backup.restoredSome',
    ] as const) {
      expect(t(key, one), key).not.toMatch(/\b1 (\w+s|were)\b/)
    }
  })
})

// The stylesheet chooses how lines break by the document's language
// (`keep-all` everywhere but Japanese, strict breaking in Japanese), so the
// interface language has to be on the root element.
describe('the document language', () => {
  test('follows the interface language', () => {
    i18n.set('ja')
    expect(document.documentElement.lang).toBe('ja')
    i18n.set('ko')
    expect(document.documentElement.lang).toBe('ko')
    i18n.set('en')
    expect(document.documentElement.lang).toBe('en')
  })

  // Set before the first screen mounts, so the first paint already breaks
  // lines the way the language wants.
  test('is the starting language before anything is picked', async () => {
    localStorage.setItem(STORED_LOCALE, 'ja')
    document.documentElement.lang = ''
    vi.resetModules()
    try {
      await import('./i18n.svelte')
      expect(document.documentElement.lang).toBe('ja')
    } finally {
      localStorage.clear()
      document.documentElement.lang = i18n.locale
    }
  })
})

const APP_CSS = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', 'app.css'), 'utf8')

/// The innermost rules of a stylesheet, with the selector each one sits
/// under; enough for `app.css`, which has no strings holding braces.
function innermostRules(css: string) {
  const bare = css.replace(/\/\*[\s\S]*?\*\//g, '')
  return [...bare.matchAll(/([^{};]+)\{([^{}]*)\}/g)].map(([, selector, body]) => ({
    selector: selector.trim().replace(/\s+/g, ' '),
    body,
  }))
}

// Under `keep-all` a Japanese sentence is one unbreakable word that sets the
// width of its row; only short, whole-word things, and text that says it is
// Korean, may have it there.
const KEEP_ALL_IN_JAPANESE = [
  ':where(:root:lang(ja)) :where(button, .whole-words)',
  ':where(.content-lang[lang]:lang(ko))',
]

describe('the stylesheet', () => {
  const rules = innermostRules(APP_CSS)

  test('keeps no Japanese-wide `keep-all` on the body', () => {
    const body = rules.filter((rule) => rule.selector === 'body')
    expect(body.length).toBeGreaterThan(0)
    for (const rule of body) expect(rule.body).not.toMatch(/word-break/)
  })

  test('keeps words whole only away from Japanese, or on short labels', () => {
    const keepAll = rules.filter((rule) => /word-break:\s*keep-all/.test(rule.body))
    expect(keepAll.length).toBeGreaterThan(0)
    for (const { selector } of keepAll) {
      const awayFromJapanese = selector.includes(':not(:lang(ja))')
      expect(awayFromJapanese || KEEP_ALL_IN_JAPANESE.includes(selector), selector).toBe(true)
    }
  })
})

describe('line breaking, as computed', () => {
  let sheet: HTMLStyleElement

  beforeEach(() => {
    sheet = document.createElement('style')
    sheet.textContent = APP_CSS
    document.head.append(sheet)
    document.body.innerHTML = `
      <span class="confirm whole-words">確認の文</span>
      <button>ボタンの名前</button>
      <label class="check"><input type="checkbox" />長い説明の文</label>
      <h2 class="content-lang" lang="ko">자리표시 제목</h2>
      <h2 class="content-lang" lang="ja">プレースホルダーの題</h2>
      <h2 class="content-lang" lang="en">A placeholder title</h2>
      <button><span class="content-lang" lang="ja">ボタンの中の題</span></button>
      <p class="detail" lang="en">실패한 폴더 이름</p>`
  })

  afterEach(() => {
    sheet.remove()
    document.body.innerHTML = ''
    i18n.set('en')
  })

  const wordBreak = (element: Element | null) => (element ? getComputedStyle(element).wordBreak : 'missing')

  test('keeps words whole in English and Korean, as before', () => {
    for (const locale of ['en', 'ko'] as const) {
      i18n.set(locale)
      expect(wordBreak(document.body)).toBe('keep-all')
      expect(getComputedStyle(document.body).lineBreak).not.toBe('strict')
    }
  })

  test('lets Japanese text break, strictly', () => {
    i18n.set('ja')
    expect(wordBreak(document.body)).not.toBe('keep-all')
    expect(getComputedStyle(document.body).lineBreak).toBe('strict')
    expect(wordBreak(document.querySelector('label'))).not.toBe('keep-all')
  })

  test('keeps a Japanese button or short label whole', () => {
    i18n.set('ja')
    expect(wordBreak(document.querySelector('button'))).toBe('keep-all')
    expect(wordBreak(document.querySelector('.whole-words'))).toBe('keep-all')
  })

  const content = (lang: string | null) =>
    [...document.querySelectorAll('h2.content-lang')].find((element) => element.getAttribute('lang') === lang) ??
    null

  // Content says its own language, so it breaks the same under every
  // interface: Korean at spaces, Japanese anywhere but strictly.
  for (const locale of ['en', 'ko', 'ja'] as const) {
    test(`breaks Korean content at spaces under the ${locale} interface`, () => {
      i18n.set(locale)
      expect(wordBreak(content('ko'))).toBe('keep-all')
    })

    test(`breaks Japanese content strictly under the ${locale} interface`, () => {
      i18n.set(locale)
      const japanese = content('ja')
      expect(wordBreak(japanese)).toBe('normal')
      expect(japanese && getComputedStyle(japanese).lineBreak).toBe('strict')
      const inButton = document.querySelector('button .content-lang')
      expect(wordBreak(inButton)).toBe('normal')
      expect(inButton && getComputedStyle(inButton).lineBreak).toBe('strict')
    })

    // Only work content is broken by its own language; any other `lang`
    // mark, such as the English failure detail in Settings, inherits.
    test(`leaves a lang mark that is not content to the interface under the ${locale} interface`, () => {
      i18n.set(locale)
      expect(wordBreak(document.querySelector('p.detail'))).toBe(wordBreak(document.body))
      expect(getComputedStyle(document.documentElement).wordBreak).toBe('normal')
    })

    test(`leaves English content to break at spaces under the ${locale} interface`, () => {
      i18n.set(locale)
      // `line-break` only moves CJK punctuation, so what English inherits of
      // it changes nothing.
      expect(wordBreak(content('en'))).toBe('normal')
    })
  }
})
