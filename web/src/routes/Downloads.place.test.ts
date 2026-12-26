/// Back from a work to Downloads comes back to the shelf, order and find the
/// work was opened from, so the opened card sits among the cards it sat
/// among, and focus goes back to it rather than to a former neighbour.

import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte'
import type { DownloadItem } from '../lib/api'
import { keepPlace } from '../lib/place'
import { t } from '../lib/i18n.svelte'
import Downloads from './Downloads.svelte'

const HEIGHT = 300
/// Twelve works, newest first; the even ones are on shelf `A`.
const IDS = Array.from({ length: 12 }, (_, at) => 777000012 - at)
/// What the find answers: four of them on shelf `A` and one off it.
const FOUND = [777000012, 777000010, 777000008, 777000004, 777000003]
/// Shelf `A`, found, lowest number first.
const NARROWED = [777000004, 777000008, 777000010, 777000012]

const finding = vi.hoisted(() => vi.fn())
/// How long the box waits after a key before it asks (`Downloads.svelte`).
const TYPING_PAUSE = 250
const shelvesAsked = vi.hoisted(() => vi.fn())

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', async () => await import('../testing/CardStub.svelte'))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  downloads: async () => ({
    items: IDS.map(
      (id): DownloadItem => ({
        id,
        title: `title ${id}`,
        language: null,
        pages: 1,
        have: 1,
        bytes: 1024,
        added_at: id,
        complete: true,
        folder: id % 2 === 0 ? 'A' : null,
        job: { running: false, wanted: 0, fetched: 0, failed: 0, error: null },
      }),
    ),
    bytes: 12 * 1024,
  }),
  folders: () => shelvesAsked(),
  findDownloads: (q: string) => finding(q),
}))

const links = () => [...document.querySelectorAll<HTMLElement>('main a[href^="#/g/"]')]
const shown = () => links().map((link) => Number(link.getAttribute('href')!.slice('#/g/'.length)))
const card = (id: number) => document.querySelector<HTMLElement>(`main a[href="#/g/${id}"]`)!
const shelfA = () => screen.getByRole('button', { name: /^A\b/ })
const everything = () => screen.getByRole('button', { name: new RegExp(`^${t('folders.all')}`) })
const orderBox = () => screen.getByRole('combobox', { name: t('sort.by') }) as HTMLSelectElement
const findBox = () => screen.getByRole('searchbox') as HTMLInputElement
const stayOnList = (event: Event) => event.preventDefault()
let teardown: (() => void) | undefined

function scrolled(y: number) {
  Object.defineProperty(window, 'scrollY', { configurable: true, value: y })
}

/// Opens the screen, picks shelf `A`, lowest number first, finds `glasses`
/// and opens 777000008, which sits between 777000004 and 777000010 there and
/// between 777000009 and 777000007 in the full list.
async function openedFromFind() {
  const first = render(Downloads)
  await waitFor(() => expect(links()).toHaveLength(12))
  await fireEvent.click(shelfA())
  await fireEvent.change(orderBox(), { target: { value: 'idAsc' } })
  await fireEvent.input(findBox(), { target: { value: 'glasses' } })
  await waitFor(() => expect(shown()).toEqual(NARROWED))
  scrolled(150)
  const leaving = keepPlace({ returnFocus: true })
  card(777000008).click()
  leaving()
  first.unmount()
  scrolled(0)
}

beforeEach(() => {
  history.replaceState(null, '')
  shelvesAsked.mockReset()
  shelvesAsked.mockResolvedValue([{ name: 'A', works: 6 }])
  finding.mockReset()
  finding.mockResolvedValue({ ids: FOUND, untagged: 0, filling: false })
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
  vi.useRealTimers()
  teardown?.()
  teardown = undefined
  document.removeEventListener('click', stayOnList)
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

test('a fresh visit starts on every work, newest first, found by nothing', async () => {
  render(Downloads)
  await waitFor(() => expect(links()).toHaveLength(12))
  expect(everything()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('added')
  expect(findBox().value).toBe('')
  expect(shown()).toEqual(IDS)
})

test('a shelf, an order and an answered find replace the entry rather than adding one', async () => {
  // On the fake clock, so the keys land inside the typing pause however
  // loaded the machine running the case is.
  vi.useFakeTimers()
  render(Downloads)
  await vi.advanceTimersByTimeAsync(50)
  expect(links()).toHaveLength(12)
  const length = history.length
  const replacing = vi.spyOn(history, 'replaceState')
  await fireEvent.click(shelfA())
  await fireEvent.change(orderBox(), { target: { value: 'idAsc' } })
  for (const typed of ['g', 'gl', 'gla', 'glasses']) {
    await fireEvent.input(findBox(), { target: { value: typed } })
    await vi.advanceTimersByTimeAsync(TYPING_PAUSE - 50)
  }
  await vi.advanceTimersByTimeAsync(TYPING_PAUSE)
  expect(history.state?.tsuburuView).toEqual({ shelf: 'A', order: 'idAsc', find: 'glasses' })
  // One write for the shelf, one for the order and one once the find was
  // answered, not one for every key.
  expect(finding).toHaveBeenCalledTimes(1)
  expect(replacing).toHaveBeenCalledTimes(3)
  expect(history.length).toBe(length)
  await fireEvent.input(findBox(), { target: { value: '' } })
  await vi.advanceTimersByTimeAsync(0)
  expect(history.state?.tsuburuView.find).toBe('')
})

test('Back brings the shelf, order and find back, and focus to the opened card', async () => {
  await openedFromFind()
  render(Downloads)
  teardown = keepPlace({ returnFocus: true })
  await waitFor(() => expect(document.activeElement).toBe(card(777000008)))
  expect(shelfA()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('idAsc')
  expect(findBox().value).toBe('glasses')
  expect(shown()).toEqual(NARROWED)
  expect(window.scrollY).toBe(150)
})

test('a reload brings the shelf, order and find back, without moving focus', async () => {
  await openedFromFind()
  render(Downloads)
  teardown = keepPlace({ returnFocus: false })
  await waitFor(() => expect(window.scrollY).toBe(150))
  expect(shown()).toEqual(NARROWED)
  expect(shelfA()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('idAsc')
  expect(findBox().value).toBe('glasses')
  expect(document.activeElement).toBe(document.body)
})

test('an entry noted before shelves, orders and finds were kept starts on the defaults', async () => {
  // What 0.6.25 left on the entry: the place, and nothing about the view.
  history.replaceState(
    {
      tsuburuPlace: {
        at: { href: '#/g/777000005', nth: 0, top: 0 },
        after: [{ href: '#/g/777000004', nth: 0, top: 300 }],
        before: [{ href: '#/g/777000006', nth: 0, top: -300 }],
        opened: true,
        scrollY: 2100,
      },
    },
    '',
  )
  render(Downloads)
  teardown = keepPlace({ returnFocus: true })
  await waitFor(() => expect(document.activeElement).toBe(card(777000005)))
  expect(everything()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('added')
  expect(findBox().value).toBe('')
  expect(window.scrollY).toBe(2100)
  expect(finding).not.toHaveBeenCalled()
})

test('a view the app does not know is the default one', async () => {
  history.replaceState({ tsuburuView: { shelf: 7, order: 'sideways', find: ['x'] } }, '')
  render(Downloads)
  await waitFor(() => expect(links()).toHaveLength(12))
  expect(everything()).toHaveAttribute('aria-pressed', 'true')
  expect(orderBox().value).toBe('added')
  expect(findBox().value).toBe('')
})

test('a shelf gone since the entry was noted gives way to every work once the shelves are known', async () => {
  history.replaceState({ tsuburuView: { shelf: 'gone', order: 'title' } }, '')
  render(Downloads)
  await waitFor(() => expect(everything()).toHaveAttribute('aria-pressed', 'true'))
  expect(links()).toHaveLength(12)
  expect(orderBox().value).toBe('title')
})

test('a held shelf is kept when the shelves could not be asked', async () => {
  shelvesAsked.mockRejectedValue(new Error('offline'))
  history.replaceState({ tsuburuView: { shelf: 'gone' } }, '')
  render(Downloads)
  await waitFor(() => expect(shelvesAsked).toHaveBeenCalled())
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(everything()).toHaveAttribute('aria-pressed', 'false')
  expect(history.state?.tsuburuView).toEqual({ shelf: 'gone' })
})
