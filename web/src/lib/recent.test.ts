/// Recent searches are held for the server, never in the page's storage.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { forget, recent, remember } from './recent'

const storage = [
  vi.spyOn(Storage.prototype, 'getItem'),
  vi.spyOn(Storage.prototype, 'setItem'),
  vi.spyOn(Storage.prototype, 'removeItem'),
]

beforeEach(() => forget())
afterEach(() => {
  for (const spy of storage) {
    expect(spy).not.toHaveBeenCalled()
    spy.mockClear()
  }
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
