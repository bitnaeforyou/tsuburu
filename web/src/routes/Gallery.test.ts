/// Saving reading progress is also what tells the server a work was read,
/// which keeps it out of what the reader shares. It must not hang on the
/// quiet second the save waits for, nor on the library having opened.

import { tick } from 'svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, render } from '@testing-library/svelte'
import Gallery from './Gallery.svelte'
import { parse, toGallery } from '../lib/router'

const saved = vi.hoisted(() => ({ calls: [] as [number, number][] }))
const shelf = vi.hoisted(() => ({ unavailable: false }))

vi.mock('../lib/LocalePicker.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Grid.svelte', () => ({ default: () => {} }))
vi.mock('../lib/ReaderView.svelte', () => ({ default: () => {} }))
vi.mock('../lib/ReaderBar.svelte', () => ({ default: () => {} }))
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
    pages: [0, 1, 2].map(() => ({ src: `/img/${'a'.repeat(64)}.avif`, width: 10, height: 20 })),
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

beforeEach(() => {
  saved.calls = []
  shelf.unavailable = false
  vi.useFakeTimers()
  vi.stubGlobal('scrollTo', vi.fn())
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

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

  expect(location.hash).toBe(toGallery(WORK + 1, 0))
})
