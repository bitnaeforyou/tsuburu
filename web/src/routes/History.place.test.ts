/// Back from a work to History: reading the work moved it to the top of the
/// list, and the reader comes back to where they were in it, with focus on
/// the card that followed it rather than on the work, now at the top.

import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { render, waitFor } from '@testing-library/svelte'
import { keepPlace } from '../lib/place'
import History from './History.svelte'

const shelf = vi.hoisted(() => ({ ids: [] as number[] }))
const HEIGHT = 300

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', async () => await import('../testing/CardStub.svelte'))
vi.mock('../lib/library.svelte', () => ({
  library: { load: async () => {} },
  read: { forget: () => {} },
}))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  updateState: () => new Promise(() => {}),
  history: async () => ({
    items: shelf.ids.map((id) => ({
      id,
      title: 'placeholder',
      language: null,
      kind: null,
      pages: 1,
      thumbnail_hash: null,
      last_seen_at: 0,
      last_page: 0,
    })),
  }),
}))

const links = () => [...document.querySelectorAll<HTMLElement>('main a[href^="#/g/"]')]
const card = (id: number) => document.querySelector<HTMLElement>(`main a[href="#/g/${id}"]`)!
const stayOnList = (event: Event) => event.preventDefault()

function scrolled(y: number) {
  Object.defineProperty(window, 'scrollY', { configurable: true, value: y })
}

beforeEach(() => {
  history.replaceState(null, '')
  document.addEventListener('click', stayOnList)
  scrolled(0)
  vi.stubGlobal('scrollTo', vi.fn((_x: number, y: number) => scrolled(y)))
  vi.stubGlobal('scrollBy', vi.fn((_x: number, dy: number) => scrolled(window.scrollY + dy)))
  // One card under another, wherever it is in the list now.
  vi.spyOn(HTMLAnchorElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    const at = links().indexOf(this)
    return { top: at * HEIGHT - window.scrollY, bottom: (at + 1) * HEIGHT - window.scrollY } as DOMRect
  })
})

afterEach(() => {
  document.removeEventListener('click', stayOnList)
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

test('a work read moves to the top, and Back keeps the reader where they were', async () => {
  shelf.ids = Array.from({ length: 60 }, (_, at) => 777000001 + at)
  const first = render(History)
  await waitFor(() => expect(links()).toHaveLength(60))
  scrolled(11580)
  let teardown = keepPlace({ returnFocus: true })
  card(777000040).click()
  teardown()
  first.unmount()

  // Reading it stamped it, so it comes first now.
  shelf.ids = [777000040, ...shelf.ids.filter((id) => id !== 777000040)]
  scrolled(0)
  render(History)
  teardown = keepPlace({ returnFocus: true })
  await waitFor(() => expect(document.activeElement).toBe(card(777000041)))
  expect(window.scrollY).toBe(11580)
  expect(card(777000041).getBoundingClientRect().top).toBe(420)
  teardown()
})
