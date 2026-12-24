import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { beforeEach, describe, expect, test } from 'vitest'
import { i18n, kindName, languageName, namespaced, t } from './i18n.svelte'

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
    // iOS 14.0 to 14.4 has no Intl.DisplayNames.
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
// (`keep-all` in Korean only, strict breaking in Japanese), so the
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
})

describe('the stylesheet', () => {
  test('keeps Korean words whole without doing the same to Japanese', () => {
    const css = readFileSync(join(process.cwd(), 'src', 'app.css'), 'utf8')
    const rules = [...css.matchAll(/([^{}]+)\{([^}]*)\}/g)].map(([, selector, body]) => ({
      selector: selector.replace(/\/\*[\s\S]*?\*\//g, '').trim(),
      body,
    }))
    const keepAll = rules.filter((rule) => /word-break:\s*keep-all/.test(rule.body))
    expect(keepAll.map((rule) => rule.selector)).toEqual([':root:lang(ko) body'])
    const strict = rules.filter((rule) => /line-break:\s*strict/.test(rule.body))
    expect(strict.map((rule) => rule.selector)).toEqual([':root:lang(ja) body'])
  })
})
