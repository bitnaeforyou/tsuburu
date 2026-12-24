/// Marking an element while the layout needs it.

import { afterEach, describe, expect, test, vi } from 'vitest'
import { keepMarking, mark, overflows, wraps } from './layoutMark'

/// jsdom lays nothing out: the bar is `width()` wide and its content
/// `contentWidth`, which sees whether the item is marked at that moment.
function barWith(width: () => number, contentWidth: (marked: boolean) => number) {
  const bar = document.createElement('header')
  const item = document.createElement('span')
  bar.append(item)
  Object.defineProperty(bar, 'clientWidth', { get: width })
  Object.defineProperty(bar, 'scrollWidth', {
    get: () => Math.max(width(), contentWidth(item.classList.contains('tight'))),
  })
  return { bar, item }
}

/// A row of two buttons whose rectangles the test sets.
function rowOf(first: Partial<DOMRect>, last: Partial<DOMRect>) {
  const row = document.createElement('div')
  for (const rect of [first, last]) {
    const button = document.createElement('button')
    button.getBoundingClientRect = () => ({ top: 0, bottom: 0, height: 0, ...rect }) as DOMRect
    row.append(button)
  }
  return row
}

describe('mark', () => {
  test('marks the item when the bar would scroll sideways without the mark', () => {
    const { bar, item } = barWith(() => 320, (marked) => (marked ? 305 : 330))
    mark(item, 'tight', () => overflows(bar))
    expect(item.classList.contains('tight')).toBe(true)
  })

  test('leaves the item alone when the bar has room', () => {
    const { bar, item } = barWith(() => 360, (marked) => (marked ? 305 : 330))
    mark(item, 'tight', () => overflows(bar))
    expect(item.classList.contains('tight')).toBe(false)
  })

  test('takes the mark off again once the bar has room for the full size', () => {
    let width = 320
    const { bar, item } = barWith(() => width, (marked) => (marked ? 305 : 330))
    mark(item, 'tight', () => overflows(bar))
    width = 360
    mark(item, 'tight', () => overflows(bar))
    expect(item.classList.contains('tight')).toBe(false)
  })
})

describe('wraps', () => {
  test('is true when the last button starts below the first', () => {
    expect(wraps(rowOf({ top: 0, bottom: 44, height: 44 }, { top: 48, bottom: 92, height: 44 }))).toBe(true)
  })

  test('is false for one line', () => {
    expect(wraps(rowOf({ top: 0, bottom: 44, height: 44 }, { top: 0, bottom: 44, height: 44 }))).toBe(false)
  })

  test('is false for a row that is not drawn, or has no buttons', () => {
    expect(wraps(rowOf({}, {}))).toBe(false)
    expect(wraps(document.createElement('div'))).toBe(false)
  })
})

describe('keepMarking', () => {
  afterEach(() => vi.unstubAllGlobals())

  test('marks again whenever something watched is resized, until stopped', () => {
    const watched: Element[] = []
    let resized: () => void = () => {}
    const disconnect = vi.fn()
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(callback: () => void) {
          resized = callback
        }
        observe(target: Element) {
          watched.push(target)
        }
        disconnect = disconnect
      },
    )
    let wide = true
    const { bar, item } = barWith(() => 320, (marked) => (marked ? 305 : wide ? 330 : 300))
    const stop = keepMarking([bar, item], item, 'tight', () => overflows(bar))
    expect(watched).toEqual([bar, item])
    resized()
    expect(item.classList.contains('tight')).toBe(true)
    wide = false
    resized()
    expect(item.classList.contains('tight')).toBe(false)
    stop()
    expect(disconnect).toHaveBeenCalled()
  })

  test('does nothing where there is no ResizeObserver', () => {
    vi.stubGlobal('ResizeObserver', undefined)
    const { bar, item } = barWith(() => 320, () => 330)
    expect(() => keepMarking([bar, item], item, 'tight', () => overflows(bar))()).not.toThrow()
    expect(item.classList.contains('tight')).toBe(false)
  })
})
