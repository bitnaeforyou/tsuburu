/// Saving reading progress is also what tells the server a work was read,
/// which keeps it out of what the reader shares. It must not hang on the
/// quiet second the save waits for, nor on the library having opened.

import { tick } from 'svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render } from '@testing-library/svelte'
import Gallery from './Gallery.svelte'
import { t } from '../lib/i18n.svelte'
import { heldPlace, keepPlace } from '../lib/place'
import { parse, toGallery, toSearch } from '../lib/router'

const saved = vi.hoisted(() => ({ calls: [] as [number, number][] }))
const shelf = vi.hoisted(() => ({ unavailable: false }))
const work = vi.hoisted(() => ({ pages: 3 }))
/// Turns the page the way the reader's bars do, through their bound `current`.
const bar = vi.hoisted(() => ({ turn: (page: number) => void page }))

vi.mock('../lib/LocalePicker.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Grid.svelte', () => ({ default: () => {} }))
vi.mock('../lib/ReaderView.svelte', () => ({ default: () => {} }))
vi.mock('../lib/ReaderBar.svelte', () => ({
  default: (_anchor: unknown, props: { current: number }) => {
    bar.turn = (page) => {
      props.current = page
    }
  },
}))
vi.mock('../lib/PageGrid.svelte', () => ({ default: () => {} }))
vi.mock('../lib/ReadHint.svelte', () => ({ default: () => {} }))
vi.mock('../lib/CopyNumber.svelte', () => ({ default: () => {} }))
vi.mock('../lib/library.svelte', () => ({
  library: {
    load: async () => {},
    has: () => false,
    get unavailable() {
      return shelf.unavailable
    },
  },
  downloaded: { note: () => {}, forget: () => {} },
  read: { note: () => {} },
}))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  gallery: async (id: number) => ({
    id,
    title: 'placeholder',
    japanese_title: null,
    kind: 'manga',
    language: 'korean',
    date: null,
    tags: [],
    artists: [],
    groups: [],
    characters: [],
    series: [],
    pages: Array.from({ length: work.pages }, () => ({ src: `/img/${'a'.repeat(64)}.avif`, width: 10, height: 20 })),
  }),
  history: async () => ({ items: [] }),
  downloadStatus: async () => null,
  keywords: async () => ({ words: [] }),
  nearWorks: async () => [],
  recordProgress: async (id: number, page: number) => {
    saved.calls.push([id, page])
    return {}
  },
}))

const WORK = 777_000_001
/// The quiet the reader's address waits for, as `Gallery.svelte` sets it.
const ADDRESS_DELAY = 400

beforeEach(() => {
  saved.calls = []
  shelf.unavailable = false
  work.pages = 3
  vi.useFakeTimers()
  vi.stubGlobal('scrollTo', vi.fn())
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  history.replaceState(null, '', '#/')
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

/// Turns the page as the reader does: the screen's props stay as they are.
/// `rerender` replaces every prop at once, which also starts again whatever
/// watches the work's id.
async function turnTo(page: number) {
  bar.turn(page)
  await settle()
}

async function settle() {
  for (let i = 0; i < 5; i++) {
    await Promise.resolve()
    await tick()
  }
}

test('a page left before the quiet second is up is still saved', async () => {
  const shown = render(Gallery, { id: WORK, startPage: 1 })
  await settle()
  vi.advanceTimersByTime(300)
  expect(saved.calls).toEqual([])

  await shown.rerender({ id: WORK, startPage: null })
  await settle()

  expect(saved.calls).toEqual([[WORK, 1]])
  vi.advanceTimersByTime(5000)
  expect(saved.calls).toEqual([[WORK, 1]])
})

test('closing the screen mid-page saves the page on screen, once', async () => {
  const shown = render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  await shown.rerender({ id: WORK, startPage: 2 })
  await settle()

  shown.unmount()

  expect(saved.calls).toEqual([[WORK, 2]])
})

test('leaving the page itself saves at once', async () => {
  render(Gallery, { id: WORK, startPage: 0 })
  await settle()

  dispatchEvent(new Event('pagehide'))

  expect(saved.calls).toEqual([[WORK, 0]])
})

// A phone shell sends no pagehide when the app is put away and then ended;
// the page being hidden is the last thing it hears.
test('hiding the page saves at once', async () => {
  render(Gallery, { id: WORK, startPage: 0 })
  await settle()

  vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
  document.dispatchEvent(new Event('visibilitychange'))

  expect(saved.calls).toEqual([[WORK, 0]])
})

test('moving to another work inside the quiet second saves the first, once', async () => {
  const shown = render(Gallery, { id: WORK, startPage: 1 })
  await settle()
  vi.advanceTimersByTime(300)

  await shown.rerender({ id: WORK + 1, startPage: 1 })
  await settle()

  expect(saved.calls).toEqual([[WORK, 1]])
  vi.advanceTimersByTime(5000)
  expect(saved.calls.filter(([work]) => work === WORK)).toEqual([[WORK, 1]])
})

test('progress is sent when the library could not be opened', async () => {
  shelf.unavailable = true
  render(Gallery, { id: WORK, startPage: 0 })
  await settle()

  vi.advanceTimersByTime(1000)

  expect(saved.calls).toEqual([[WORK, 0]])
})

test('the gallery page itself, not reading, saves nothing', async () => {
  const shown = render(Gallery, { id: WORK, startPage: null })
  await settle()
  vi.advanceTimersByTime(5000)
  shown.unmount()

  expect(saved.calls).toEqual([])
})

// Back after the reader's info button, or the iPhone's forward edge swipe,
// opens the reader at the page in its address. That must be the page reached,
// not the one reading started at, or the save puts the place back.
test('coming back to the reader through history keeps the page reached', async () => {
  history.replaceState(null, '', toGallery(WORK, 0))
  const entries = history.length
  const shown = render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  // The reader view is a stub here, so the page is turned through the address.
  await shown.rerender({ id: WORK, startPage: 2 })
  await settle()
  vi.advanceTimersByTime(ADDRESS_DELAY)

  const readerAddress = location.hash
  expect(readerAddress).toBe(toGallery(WORK, 2))
  expect(history.length).toBe(entries)

  await shown.rerender({ id: WORK, startPage: null })
  await settle()
  const back = parse(readerAddress)
  await shown.rerender({ id: WORK, startPage: back.name === 'gallery' ? back.page : null })
  await settle()
  vi.advanceTimersByTime(5000)

  expect(saved.calls.at(-1)).toEqual([WORK, 2])
  expect(saved.calls.some(([, page]) => page === 0)).toBe(false)
})

test('the address is left alone when it is not this reader', async () => {
  history.replaceState(null, '', toGallery(WORK + 1, 0))
  const shown = render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  await shown.rerender({ id: WORK, startPage: 2 })
  await settle()
  vi.advanceTimersByTime(ADDRESS_DELAY)

  expect(location.hash).toBe(toGallery(WORK + 1, 0))
})

// Safari refuses more than about a hundred history writes in thirty seconds,
// and dragging the scrubber across a long work turns a page per step.
test('scrubbing across a long work writes the address once', async () => {
  work.pages = 150
  history.replaceState(null, '', toGallery(WORK, 0))
  render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  const writes = vi.spyOn(history, 'replaceState')
  for (let page = 1; page < 150; page++) await turnTo(page)
  vi.advanceTimersByTime(ADDRESS_DELAY)

  expect(writes).toHaveBeenCalledTimes(1)
  expect(location.hash).toBe(toGallery(WORK, 149))
})

// The lists keep their place on the history entry's state; the reader's
// address must not drop it.
test('the address write keeps the history entry state', async () => {
  history.replaceState({ tsuburuPlace: { count: 3 } }, '', toGallery(WORK, 0))
  render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  await turnTo(2)
  vi.advanceTimersByTime(ADDRESS_DELAY)

  expect(location.hash).toBe(toGallery(WORK, 2))
  expect(history.state).toEqual({ tsuburuPlace: { count: 3 } })
})

test('a refused address write is caught and warned about once', async () => {
  // The warning is said once per document, by a flag in the module, and a
  // fresh copy of the module brings a second Svelte runtime with it. So this
  // must stay the first case in the file whose write throws: one before it
  // would have said the warning already.
  history.replaceState(null, '', toGallery(WORK, 0))
  render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
  vi.spyOn(history, 'replaceState').mockImplementation(() => {
    throw new DOMException('too many calls', 'SecurityError')
  })
  for (const page of [1, 2, 1]) {
    await turnTo(page)
    expect(() => vi.advanceTimersByTime(ADDRESS_DELAY)).not.toThrow()
  }

  expect(warn).toHaveBeenCalledTimes(1)
  expect(location.hash).toBe(toGallery(WORK, 0))
})

test('the info button writes the page reached before it leaves', async () => {
  history.replaceState(null, '', toGallery(WORK, 0))
  const shown = render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  await turnTo(2)
  const writes = vi.spyOn(history, 'replaceState')

  const info = shown.container.querySelector('button.info')
  if (!info) throw new Error('the reader has no info button')
  await fireEvent.click(info)

  expect(writes).toHaveBeenCalledWith(null, '', toGallery(WORK, 2))
  expect(location.hash).toBe(toGallery(WORK))
})

test('leaving the page itself writes the page reached at once', async () => {
  history.replaceState(null, '', toGallery(WORK, 0))
  render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  await turnTo(2)
  expect(location.hash).toBe(toGallery(WORK, 0))

  dispatchEvent(new Event('pagehide'))

  expect(location.hash).toBe(toGallery(WORK, 2))
})

test("the reader's Back writes the page reached before the history moves on", async () => {
  history.replaceState(null, '', toGallery(WORK))
  history.pushState(null, '', toGallery(WORK, 0))
  const shown = render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  await turnTo(2)
  const writes = vi.spyOn(history, 'replaceState')
  const back = vi.spyOn(history, 'back').mockImplementation(() => {})

  await fireEvent.click(shown.getAllByTitle(t('gallery.back'))[0])

  expect(writes).toHaveBeenCalledWith(null, '', toGallery(WORK, 2))
  expect(back).toHaveBeenCalledTimes(1)
  expect(writes.mock.invocationCallOrder[0]).toBeLessThan(back.mock.invocationCallOrder[0])
})

test('a write that comes due after the address moved on is dropped', async () => {
  history.replaceState(null, '', toGallery(WORK, 0))
  render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  await turnTo(2)
  // A browser Back inside the quiet: the address is the work's page now.
  history.replaceState(null, '', toGallery(WORK))
  const writes = vi.spyOn(history, 'replaceState')
  vi.advanceTimersByTime(ADDRESS_DELAY)

  expect(writes).not.toHaveBeenCalled()
  expect(location.hash).toBe(toGallery(WORK))
})

// A held arrow key never lets the page stay put for the quiet; without a
// longest wait a browser Back at its end found the address where it began.
test('pages that keep turning still write the address every two seconds', async () => {
  work.pages = 150
  history.replaceState(null, '', toGallery(WORK, 0))
  render(Gallery, { id: WORK, startPage: 0 })
  await settle()
  const writes = vi.spyOn(history, 'replaceState')
  for (let page = 1; page <= 50; page++) {
    await turnTo(page)
    vi.advanceTimersByTime(100)
  }

  // Five seconds of turns 100 ms apart: at the two- and four-second marks.
  expect(writes).toHaveBeenCalledTimes(2)
  expect(location.hash).toBe(toGallery(WORK, 40))
  vi.advanceTimersByTime(ADDRESS_DELAY)
  expect(location.hash).toBe(toGallery(WORK, 50))
})

/// Until the history has gone to another entry. jsdom moves through it a
/// task later, as browsers do: a zero-delay timer that sets another one, on
/// the faked clock, which moves a zero delay set while it ticks one
/// millisecond on. So a traversal takes exactly 1 ms of fake time, and what
/// was pending before it for longer still is after it.
async function traversed(move: () => void) {
  const moved = new Promise((resolve) => addEventListener('popstate', resolve, { once: true }))
  move()
  await vi.advanceTimersByTimeAsync(1)
  await moved
  await settle()
}

function listOf(ids: number[]) {
  const main = document.body.appendChild(document.createElement('main'))
  for (const listed of ids) {
    const link = main.appendChild(document.createElement('a'))
    link.href = `#/g/${listed}`
    link.textContent = String(listed)
  }
  return main
}

// The two keep their state on history entries of their own: the list its
// place, the reader its page. Reading and going back twice must leave the
// list's entry as it was noted.
test("the list's place survives the reader's address writes, and Back twice puts it back", async () => {
  const LISTED = [WORK - 1, WORK, WORK + 1]
  const stayOnList = (event: Event) => event.preventDefault()
  document.addEventListener('click', stayOnList)
  try {
    const listAddress = toSearch({ query: 'glasses' })
    history.replaceState(null, '', listAddress)
    let list = listOf(LISTED)
    const keeping = keepPlace({ returnFocus: true })
    list.querySelectorAll('a')[1].click()
    keeping()
    const noted = heldPlace()
    expect(noted?.at?.href).toBe(toGallery(WORK))
    list.remove()

    history.pushState(null, '', toGallery(WORK))
    history.pushState(null, '', toGallery(WORK, 0))
    const shown = render(Gallery, { id: WORK, startPage: 0 })
    await settle()
    await turnTo(1)
    vi.advanceTimersByTime(ADDRESS_DELAY)
    expect(location.hash).toBe(toGallery(WORK, 1))
    // Still turning when the reader's own Back is pressed.
    await turnTo(2)
    await traversed(() => void fireEvent.click(shown.getAllByTitle(t('gallery.back'))[0]))
    expect(location.hash).toBe(toGallery(WORK))
    await shown.rerender({ id: WORK, startPage: null })
    await settle()
    vi.advanceTimersByTime(5000)

    await traversed(() => history.back())
    shown.unmount()
    expect(location.hash).toBe(listAddress)
    expect(heldPlace()).toEqual(noted)

    list = listOf(LISTED)
    const restoring = keepPlace({ returnFocus: true })
    vi.advanceTimersByTime(50)
    expect(document.activeElement).toBe(list.querySelectorAll('a')[1])
    restoring()

    // And forward again, the reader opens at the page it reached.
    await traversed(() => history.forward())
    await traversed(() => history.forward())
    expect(location.hash).toBe(toGallery(WORK, 2))
  } finally {
    document.removeEventListener('click', stayOnList)
    document.querySelectorAll('main').forEach((main) => main.remove())
  }
})
