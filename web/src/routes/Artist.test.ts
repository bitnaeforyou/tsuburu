/// Back from a work to an artist's list: the pages loaded before come back
/// from this tab without being asked for again, a reload asks for as many as
/// were loaded, and focus lands on the card that was opened.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render, waitFor } from '@testing-library/svelte'
import { t } from '../lib/i18n.svelte'
import { forgetListings } from '../lib/listings'
import { heldCount, heldPlace, keepPlace, notePlace, placeHeld } from '../lib/place'
import Artist from './Artist.svelte'

const asked = vi.hoisted(() => ({
  artist: vi.fn(),
  failFrom: Infinity,
  /** From where on an answer waits until the case ends, for a refill still running. */
  hangFrom: Infinity,
  /** Fails the answers held back, so none is left out once the case is over. */
  held: [] as ((cause: unknown) => void)[],
}))
const TOTAL = 120

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', async () => await import('../testing/CardStub.svelte'))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  artist: async (name: string, from: number, limit: number) => {
    asked.artist(name, from, limit)
    if (from >= asked.failFrom) throw new Error('offline')
    if (from >= asked.hangFrom) return new Promise((_, fail) => asked.held.push(fail))
    const ids = Array.from({ length: Math.max(0, Math.min(limit, TOTAL - from)) }, (_, at) => 777000001 + from + at)
    return { name, total: TOTAL, ids, following: false, languages: [['korean', 60]] }
  },
}))

const cards = () => document.querySelectorAll('main a[href^="#/g/"]')

/// jsdom follows a clicked link to its fragment a moment later.
const stayOnList = (event: Event) => event.preventDefault()

beforeEach(() => {
  document.addEventListener('click', stayOnList)
  asked.failFrom = Infinity
  asked.hangFrom = Infinity
  forgetListings()
  history.replaceState(null, '')
  asked.artist.mockReset()
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('scrollBy', vi.fn())
})

afterEach(() => {
  document.removeEventListener('click', stayOnList)
  asked.held.splice(0).forEach((fail) => fail(new Error('the case is over')))
  vi.unstubAllGlobals()
})

/// Opens the list and presses "load more" until `pages` are loaded.
async function loaded(pages: number) {
  const view = render(Artist, { artist: 'placeholder' })
  await waitFor(() => expect(cards()).toHaveLength(25))
  for (let page = 2; page <= pages; page++) {
    await fireEvent.click(await view.findByRole('button', { name: t('common.loadMore') }))
    await waitFor(() => expect(cards()).toHaveLength(25 * page))
  }
  return view
}

describe('an artist list', () => {
  test('notes on its history entry how many works are loaded', async () => {
    await loaded(3)
    expect(heldCount()).toBe(75)
  })

  test('comes back with every page loaded, without asking again', async () => {
    const view = await loaded(3)
    expect(asked.artist).toHaveBeenCalledTimes(3)
    view.unmount()
    asked.artist.mockClear()

    render(Artist, { artist: 'placeholder' })
    expect(cards()).toHaveLength(75)
    expect(asked.artist).not.toHaveBeenCalled()
  })

  test('reloaded, asks once for as many works as were loaded', async () => {
    const view = await loaded(3)
    view.unmount()
    // A reload keeps the history entry and loses the tab's memory.
    forgetListings()
    asked.artist.mockClear()

    render(Artist, { artist: 'placeholder' })
    await waitFor(() => expect(cards()).toHaveLength(75))
    expect(asked.artist.mock.calls).toEqual([['placeholder', 0, 75]])
  })

  test('another artist on its own entry starts at its first page', async () => {
    const view = await loaded(3)
    view.unmount()
    history.replaceState(null, '')
    asked.artist.mockClear()
    render(Artist, { artist: 'someone else' })
    await waitFor(() => expect(cards()).toHaveLength(25))
    expect(asked.artist.mock.calls).toEqual([['someone else', 0, 25]])
  })

  test('puts focus back on the card that was opened', async () => {
    const view = await loaded(3)
    let teardown = keepPlace({ returnFocus: true })
    ;(cards()[59] as HTMLElement).click()
    teardown()
    view.unmount()

    render(Artist, { artist: 'placeholder' })
    teardown = keepPlace({ returnFocus: true })
    expect(document.activeElement).toBe(cards()[59])
    expect(document.activeElement?.getAttribute('href')).toBe('#/g/777000060')
    teardown()
  })

  test('a refill cut short keeps what came, and Retry asks for the rest of it', async () => {
    // Reloaded with 110 loaded: two answers, and the second fails.
    notePlace({ count: 110 })
    asked.failFrom = 100
    const view = render(Artist, { artist: 'placeholder' })
    const retry = await view.findByRole('button', { name: t('common.retry') })
    expect(cards()).toHaveLength(100)
    expect(heldCount()).toBe(110)

    asked.failFrom = Infinity
    asked.artist.mockClear()
    await fireEvent.click(retry)
    await waitFor(() => expect(cards()).toHaveLength(110))
    expect(asked.artist.mock.calls).toEqual([['placeholder', 100, 10]])
  })

  test('a Retry that fails again keeps the count, and the next one still asks for the rest', async () => {
    notePlace({ count: 110 })
    asked.failFrom = 100
    const view = render(Artist, { artist: 'placeholder' })
    await view.findByRole('button', { name: t('common.retry') })
    expect(cards()).toHaveLength(100)

    // Still offline: the retry fails as the refill did.
    asked.artist.mockClear()
    await fireEvent.click(view.getByRole('button', { name: t('common.retry') }))
    await waitFor(() => expect(asked.artist).toHaveBeenCalledTimes(1))
    await view.findByRole('button', { name: t('common.retry') })
    expect(cards()).toHaveLength(100)
    expect(heldCount()).toBe(110)

    asked.failFrom = Infinity
    asked.artist.mockClear()
    await fireEvent.click(view.getByRole('button', { name: t('common.retry') }))
    await waitFor(() => expect(cards()).toHaveLength(110))
    expect(asked.artist.mock.calls).toEqual([['placeholder', 100, 10]])
  })

  test('another language picked while a refill runs notes the count of the list now shown', async () => {
    notePlace({ count: 110 })
    asked.hangFrom = 100
    const view = render(Artist, { artist: 'placeholder' })
    // The refill has its first hundred and waits on the rest.
    await waitFor(() => expect(asked.artist).toHaveBeenCalledWith('placeholder', 100, 10))
    asked.hangFrom = Infinity
    await fireEvent.change(view.getByRole('combobox'), { target: { value: 'korean' } })
    await waitFor(() => expect(cards()).toHaveLength(25))
    expect(heldCount()).toBe(25)
  })

  test('a refill still out when the screen goes does not hold the next list back', async () => {
    notePlace({ count: 110 })
    asked.hangFrom = 100
    const view = render(Artist, { artist: 'placeholder' })
    await waitFor(() => expect(asked.artist).toHaveBeenCalledWith('placeholder', 100, 10))
    view.unmount()

    // Back to the list the work was opened from, while that refill still asks.
    const main = document.body.appendChild(document.createElement('main'))
    main.innerHTML = '<a href="#/g/777000900">777000900</a>'
    history.replaceState({ tsuburuPlace: { at: { href: '#/g/777000900', nth: 0, top: 0 }, opened: true } }, '')
    const teardown = keepPlace({ returnFocus: true })
    expect(document.activeElement).toBe(main.querySelector('a'))
    teardown()
    main.remove()
  })

  test('another language on the same entry forgets the card the place was kept by', async () => {
    const view = await loaded(1)
    const teardown = keepPlace({ returnFocus: true })
    ;(cards()[10] as HTMLElement).click()
    expect(placeHeld()).toBe(true)
    await fireEvent.change(view.getByRole('combobox'), { target: { value: 'korean' } })
    expect(placeHeld()).toBe(false)
    expect(heldPlace()?.opened).toBe(false)
    teardown()
  })
})
