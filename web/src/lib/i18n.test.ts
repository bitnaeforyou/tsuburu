import { beforeEach, describe, expect, test } from 'vitest'
import { i18n, kindName, languageName, namespaced } from './i18n.svelte'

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

  test('is the language as hitomi wrote it when there is no translation', () => {
    expect(languageName('tagalog')).toBe('tagalog')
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
