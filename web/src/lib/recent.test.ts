/// Recent searches are held for the server, never in the page's storage.

import { afterEach, beforeEach, describe, expect, test, vi, type MockInstance } from 'vitest'
import { forget, recent, remember } from './recent'

/// Made for each test: the config restores every spy before the next one.
let storage: MockInstance[] = []

beforeEach(() => {
  storage = (['getItem', 'setItem', 'removeItem'] as const).map((method) =>
    vi.spyOn(Storage.prototype, method),
  )
  forget()
})
afterEach(() => {
  for (const spy of storage) expect(spy).not.toHaveBeenCalled()
})

describe('recent searches', () => {
  test('are newest first, once each, trimmed', () => {
    remember('one')
    remember(' two ')
    remember('one')
    remember('   ')
    expect(recent()).toEqual(['one', 'two'])
  })

  test('keep the last twelve', () => {
    for (let i = 0; i < 20; i++) remember(`q${i}`)
    expect(recent()).toHaveLength(12)
    expect(recent()[0]).toBe('q19')
    expect(recent()[11]).toBe('q8')
  })

  test('can be forgotten one at a time or all at once', () => {
    for (const q of ['a', 'b', 'c']) remember(q)
    forget('b')
    expect(recent()).toEqual(['c', 'a'])
    forget()
    expect(recent()).toEqual([])
  })
})
