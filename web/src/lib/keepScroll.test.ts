/// A screen's own scroll keeping steps aside when its history entry knows
/// which card was opened, so the two do not pull the page different ways.

import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { keepScroll } from './keepScroll.svelte'
import { notePlace } from './place'
import { held } from './traces'

beforeEach(() => {
  vi.useFakeTimers()
  history.replaceState(null, '')
  held.scroll = { history: 900 }
  vi.stubGlobal('scrollTo', vi.fn())
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  history.replaceState(null, '')
})

test('goes back to where the screen was left, reached from elsewhere', () => {
  const stop = keepScroll('history', () => true)
  vi.advanceTimersByTime(1500)
  expect(scrollTo).toHaveBeenCalledWith(0, 900)
  stop()
})

test('leaves the page alone when the entry holds the opened card', () => {
  notePlace({ at: { href: '#/g/777000002', nth: 0, top: 40 }, opened: true })
  const stop = keepScroll('history', () => true)
  vi.advanceTimersByTime(1500)
  expect(scrollTo).not.toHaveBeenCalled()
  stop()
})

test('still puts the page back when the entry was left with no card on the screen', () => {
  notePlace({ scrollY: 900 })
  const stop = keepScroll('history', () => true)
  vi.advanceTimersByTime(1500)
  expect(scrollTo).toHaveBeenCalledWith(0, 900)
  stop()
})
