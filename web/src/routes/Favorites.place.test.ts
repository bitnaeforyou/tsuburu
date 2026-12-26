/// Back from a work to Favorites comes back to the shelf and order the work
/// was opened from, so the opened card sits among the cards it sat among,
/// and focus goes back to it rather than to a former neighbour.

import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte'
import { keepPlace } from '../lib/place'
import { t } from '../lib/i18n.svelte'
import Favorites from './Favorites.svelte'

const HEIGHT = 300
/// Twelve works, newest first. The even ones are on shelf `A`, and the titles
/// run the other way round from the order they were added in.
const IDS = Array.from({ length: 12 }, (_, at) => 777000012 - at)
const ONLY_A = [{ name: 'A', works: 6 }]
const shelvesKnown = vi.hoisted(() => ({ value: [] as { name: string; works: number }[] }))

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', async () => await import('../testing/CardStub.svelte'))
vi.mock('../lib/library.svelte', () => ({
  library: { load: async () => {}, has: () => true },
}))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  favorites: async () => ({
    items: IDS.map((id) => ({
      id,
      title: `title ${1000 - (id % 1000)}`,
      language: null,
      kind: null,
      pages: 1,
      thumbnail_hash: null,
      added_at: id,
      folder: id % 2 === 0 ? 'A' : null,
    })),
  }),
  folders: async () => shelvesKnown.value,
  followedArtists: async () => [],
}))

const links = () => [...document.querySelectorAll<HTMLElement>('main a[href^="#/g/"]')]
const shown = () => links().map((link) => Number(link.getAttribute('href')!.slice('#/g/'.length)))
const card = (id: number) => document.querySelector<HTMLElement>(`main a[href="#/g/${id}"]`)!
const shelfA = () => screen.getByRole('button', { name: /^A\b/ })
const everything = () => screen.getByRole('button', { name: new RegExp(`^${t('folders.all')}`) })
const orderBox = () => screen.getByRole('combobox', { name: t('sort.by') }) as HTMLSelectElement
const stayOnList = (event: Event) => event.preventDefault()
let teardown: (() => void) | undefined

function scrolled(y: number) {
  Object.defineProperty(window, 'scrollY', { configurable: true, value: y })
}

/// Opens the screen, picks shelf `A` in title order and opens its third
/// card, 777000008, which sits between 777000010 and 777000006 there and
/// between 777000009 and 777000007 in the full list.
async function openedFromShelf() {
  const first = render(Favorites)
  await waitFor(() => expect(links()).toHaveLength(12))
  await fireEvent.click(shelfA())
  await fireEvent.change(orderBox(), { target: { value: 'title' } })
  await waitFor(() => expect(shown()).toEqual([777000012, 777000010, 777000008, 777000006, 777000004, 777000002]))
  scrolled(150)
  const leaving = keepPlace({ returnFocus: true })
  card(777000008).click()
  leaving()
  first.unmount()
  scrolled(0)
}

beforeEach(() => {
  shelvesKnown.value = ONLY_A
  history.replaceState(null, '')
  document.addEventListener('click', stayOnList)
  scrolled(0)
  vi.stubGlobal('scrollTo', vi.fn((_x: number, y: number) => scrolled(y)))
  vi.stubGlobal('scrollBy', vi.fn((_x: number, dy: number) => scrolled(window.scrollY + dy)))
  vi.spyOn(HTMLAnchorElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    const at = links().indexOf(this)
    return { top: at * HEIGHT - window.scrollY, bottom: (at + 1) * HEIGHT - window.scrollY } as DOMRect
  })
})

afterEach(() => {
  teardown?.()
  teardown = undefined
  document.removeEventListener('click', stayOnList)
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

test('a fresh visit starts on every work, newest first', async () => {
  render(Favorites)
  await waitFor(() => expect(links()).toHaveLength(12))
  expect(everything()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('added')
  expect(shown()).toEqual(IDS)
})

test('picking a shelf or an order replaces the entry rather than adding one', async () => {
  render(Favorites)
  await waitFor(() => expect(links()).toHaveLength(12))
  const length = history.length
  await fireEvent.click(shelfA())
  await fireEvent.change(orderBox(), { target: { value: 'pages' } })
  await waitFor(() => expect(history.state?.tsuburuView).toEqual({ shelf: 'A', order: 'pages' }))
  expect(history.length).toBe(length)
})

test('Back brings the shelf and order back, and focus to the opened card', async () => {
  await openedFromShelf()
  render(Favorites)
  teardown = keepPlace({ returnFocus: true })
  await waitFor(() => expect(document.activeElement).toBe(card(777000008)))
  expect(shelfA()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('title')
  expect(shown()).toEqual([777000012, 777000010, 777000008, 777000006, 777000004, 777000002])
  expect(window.scrollY).toBe(150)
})

test('a reload brings the shelf and order back, without moving focus', async () => {
  await openedFromShelf()
  render(Favorites)
  teardown = keepPlace({ returnFocus: false })
  await waitFor(() => expect(window.scrollY).toBe(150))
  expect(shelfA()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('title')
  expect(document.activeElement).toBe(document.body)
})

test('an entry noted before shelves and orders were kept starts on the defaults', async () => {
  // What 0.6.25 left on the entry: the place, and nothing about the view.
  const at = { href: '#/g/777000005', nth: 0, top: 0 }
  history.replaceState(
    {
      tsuburuPlace: {
        at,
        after: [{ href: '#/g/777000004', nth: 0, top: 300 }],
        before: [{ href: '#/g/777000006', nth: 0, top: -300 }],
        opened: true,
        scrollY: 2100,
      },
    },
    '',
  )
  render(Favorites)
  teardown = keepPlace({ returnFocus: true })
  await waitFor(() => expect(document.activeElement).toBe(card(777000005)))
  expect(everything()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('added')
  expect(window.scrollY).toBe(2100)
})

test('a view the app does not know is the default one', async () => {
  history.replaceState({ tsuburuView: { shelf: 7, order: 'sideways' } }, '')
  render(Favorites)
  await waitFor(() => expect(links()).toHaveLength(12))
  expect(everything()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('added')
})

test('a shelf gone since the entry was noted gives way to every work once the shelves are known', async () => {
  history.replaceState({ tsuburuView: { shelf: 'gone', order: 'title' } }, '')
  render(Favorites)
  await waitFor(() => expect(everything()).toHaveAttribute('aria-pressed', 'true'))
  expect(links()).toHaveLength(12)
  expect(orderBox().value).toBe('title')
})

test('with the place kept while the view changes and the list is scrolled, Back brings both back', async () => {
  // As under App: the place is kept the whole time the screen is open.
  const first = render(Favorites)
  const keeping = keepPlace({ returnFocus: true })
  await waitFor(() => expect(links()).toHaveLength(12))
  await fireEvent.click(shelfA())
  await fireEvent.change(orderBox(), { target: { value: 'title' } })
  await waitFor(() => expect(shown()).toEqual([777000012, 777000010, 777000008, 777000006, 777000004, 777000002]))
  scrolled(450)
  window.dispatchEvent(new Event('scroll'))
  // The scroll note marks the new view's first card on the screen and keeps
  // the view beside it.
  await waitFor(() => expect(history.state?.tsuburuPlace?.at?.href).toBe('#/g/777000010'))
  expect(history.state?.tsuburuView).toEqual({ shelf: 'A', order: 'title' })
  card(777000008).click()
  keeping()
  first.unmount()
  scrolled(0)

  render(Favorites)
  teardown = keepPlace({ returnFocus: true })
  await waitFor(() => expect(document.activeElement).toBe(card(777000008)))
  expect(shelfA()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('title')
  expect(window.scrollY).toBe(450)
})
