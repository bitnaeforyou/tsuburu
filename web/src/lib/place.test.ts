/// Going back from a work to the list it was opened from puts the list back:
/// the card that was opened where it sat on the screen, focus on its link,
/// and as many works loaded as before. The place lives on the history entry.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { heldCount, heldPlace, keepPlace, noteCount, notePlace, placeHeld } from './place'

/// A list of links to works, each `height` tall, laid out from `scrolled`.
function list(ids: number[], height = 300) {
  document.body.innerHTML = `<main>${ids
    .map((id) => `<article><a href="#/g/${id}"><button>star</button>${id}</a></article>`)
    .join('')}</main>`
  const links = [...document.querySelectorAll<HTMLAnchorElement>('main a')]
  links.forEach((link, at) => {
    link.getBoundingClientRect = () =>
      ({ top: at * height - window.scrollY, bottom: (at + 1) * height - window.scrollY }) as DOMRect
  })
  return links
}

function scrolled(y: number) {
  Object.defineProperty(window, 'scrollY', { configurable: true, value: y })
}

let teardown: (() => void) | undefined

beforeEach(() => {
  vi.useFakeTimers()
  history.replaceState(null, '')
  scrolled(0)
  vi.stubGlobal('scrollBy', vi.fn((_x: number, dy: number) => scrolled(window.scrollY + dy)))
  vi.stubGlobal('scrollTo', vi.fn((_x: number, y: number) => scrolled(y)))
})

afterEach(() => {
  teardown?.()
  teardown = undefined
  vi.useRealTimers()
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('the loaded page count', () => {
  test('is kept on the history entry, which a reload keeps', () => {
    noteCount(75)
    expect(heldCount()).toBe(75)
    expect(history.state).toEqual({ tsuburuPlace: { count: 75 } })
  })

  test('keeps whatever else the entry holds', () => {
    history.replaceState({ other: 1 }, '')
    noteCount(50)
    expect(history.state).toEqual({ other: 1, tsuburuPlace: { count: 50 } })
  })

  test('is none on a new entry, or one holding nonsense', () => {
    expect(heldCount()).toBe(0)
    history.replaceState({ tsuburuPlace: { count: 'lots' } }, '')
    expect(heldCount()).toBe(0)
  })
})

describe('opening a work', () => {
  test('notes which card and where it sat on the screen', () => {
    const links = list([777000001, 777000002, 777000003])
    scrolled(250)
    teardown = keepPlace()
    links[2].click()
    expect(heldPlace()).toMatchObject({ opened: '#/g/777000003', top: 350, scrollY: 250 })
  })

  test('the star inside a card opens nothing, and notes nothing', () => {
    list([777000001])
    teardown = keepPlace()
    document.querySelector('button')!.click()
    expect(heldPlace()).toBeNull()
  })

  test('a scroll afterwards makes the place the scroll, not the card', () => {
    const links = list([777000001, 777000002])
    teardown = keepPlace()
    links[1].click()
    scrolled(120)
    dispatchEvent(new Event('scroll'))
    vi.advanceTimersByTime(400)
    expect(heldPlace()).toMatchObject({ opened: undefined, scrollY: 120 })
    expect(placeHeld()).toBe(true)
  })
})

describe('coming back', () => {
  test('puts the opened card back where it sat, and focus on its link', () => {
    notePlace({ opened: '#/g/777000040', top: 120, scrollY: 11880 })
    const links = list(Array.from({ length: 75 }, (_, at) => 777000001 + at))
    teardown = keepPlace()
    // Card 40 is the 40th, 300px apart: its top is 11700 down the page.
    expect(window.scrollY).toBe(11700 - 120)
    expect(document.activeElement).toBe(links[39])
    expect(history.scrollRestoration).toBe('manual')
  })

  test('focuses without scrolling, so the focus is no jump of its own', () => {
    notePlace({ opened: '#/g/777000002', top: 0 })
    const links = list([777000001, 777000002])
    const focus = vi.spyOn(links[1], 'focus')
    teardown = keepPlace()
    expect(focus).toHaveBeenCalledWith({ preventScroll: true })
  })

  test('waits for a list that arrives later', () => {
    notePlace({ opened: '#/g/777000003', top: 50 })
    teardown = keepPlace()
    expect(scrollBy).not.toHaveBeenCalled()
    const links = list([777000001, 777000002, 777000003])
    vi.advanceTimersByTime(300)
    expect(window.scrollY).toBe(600 - 50)
    expect(document.activeElement).toBe(links[2])
  })

  test('keeps the card in place as the page around it settles', () => {
    notePlace({ opened: '#/g/777000003', top: 50 })
    let links = list([777000001, 777000002, 777000003])
    teardown = keepPlace()
    expect(window.scrollY).toBe(550)
    // Covers above it arrive and every card grows.
    links = list([777000001, 777000002, 777000003], 400)
    vi.advanceTimersByTime(300)
    expect(window.scrollY).toBe(750)
    expect(links).toHaveLength(3)
  })

  test('leaves the page to the reader once they move it', () => {
    notePlace({ opened: '#/g/777000003', top: 50 })
    teardown = keepPlace()
    dispatchEvent(new Event('touchstart'))
    list([777000001, 777000002, 777000003])
    vi.advanceTimersByTime(3000)
    expect(scrollBy).not.toHaveBeenCalled()
  })

  test('does not take focus from something the reader already focused', () => {
    notePlace({ opened: '#/g/777000002', top: 0 })
    list([777000001, 777000002])
    const box = document.createElement('input')
    document.body.append(box)
    box.focus()
    teardown = keepPlace()
    expect(document.activeElement).toBe(box)
  })

  test('a card no longer in the list leaves the list at its top', () => {
    notePlace({ opened: '#/g/777000009', top: 50, scrollY: 2000 })
    list([777000001, 777000002])
    teardown = keepPlace()
    vi.advanceTimersByTime(3000)
    expect(scrollBy).not.toHaveBeenCalled()
    expect(scrollTo).not.toHaveBeenCalled()
  })

  test('a list left by scrolling goes back to that scroll', () => {
    notePlace({ scrollY: 480 })
    list([777000001, 777000002, 777000003])
    teardown = keepPlace()
    expect(window.scrollY).toBe(480)
  })

  test('draws every card while it puts the list back, and only then', () => {
    notePlace({ opened: '#/g/777000002', top: 0 })
    list([777000001, 777000002])
    teardown = keepPlace()
    expect(document.documentElement).toHaveClass('placing')
    vi.advanceTimersByTime(3100)
    expect(document.documentElement).not.toHaveClass('placing')
  })

  test('stops drawing them all as soon as the reader moves the page', () => {
    notePlace({ opened: '#/g/777000002', top: 0 })
    list([777000001, 777000002])
    teardown = keepPlace()
    dispatchEvent(new Event('wheel'))
    expect(document.documentElement).not.toHaveClass('placing')
  })

  test('a new entry is not scrolled at all', () => {
    list([777000001])
    teardown = keepPlace()
    vi.advanceTimersByTime(3000)
    expect(scrollTo).not.toHaveBeenCalled()
    expect(scrollBy).not.toHaveBeenCalled()
    expect(document.documentElement).not.toHaveClass('placing')
  })
})
