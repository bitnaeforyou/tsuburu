import { afterEach, expect, test, vi } from 'vitest'
import { isLocale, startingLocale } from './locale'

afterEach(() => {
  localStorage.clear()
  vi.unstubAllGlobals()
})

test('a name every object inherits is not a language', () => {
  expect(isLocale('constructor')).toBe(false)
  expect(isLocale('toString')).toBe(false)
  expect(isLocale('ko')).toBe(true)
})

test('a hand-edited inherited name falls back to the browser', () => {
  localStorage.setItem('tsuburu.locale', 'constructor')
  vi.stubGlobal('navigator', { languages: ['ja-JP'], language: 'ja-JP' })
  expect(startingLocale()).toBe('ja')
})
