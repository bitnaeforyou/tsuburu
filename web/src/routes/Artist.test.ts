/// Back from a work to an artist's list: the pages loaded before come back
/// from this tab without being asked for again, a reload asks for as many as
/// were loaded, and focus lands on the card that was opened.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render, waitFor } from '@testing-library/svelte'
import { t } from '../lib/i18n.svelte'
import { forgetListings } from '../lib/listings'
import { heldCount, keepPlace } from '../lib/place'
import Artist from './Artist.svelte'

const asked = vi.hoisted(() => ({ artist: vi.fn() }))
const TOTAL = 120

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', async () => await import('../testing/CardStub.svelte'))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  artist: async (name: string, from: number, limit: number) => {
    asked.artist(name, from, limit)
    const ids = Array.from({ length: Math.max(0, Math.min(limit, TOTAL - from)) }, (_, at) => 777000001 + from + at)
    return { name, total: TOTAL, ids, following: false, languages: [] }
  },
}))

const cards = () => document.querySelectorAll('main a[href^="#/g/"]')

beforeEach(() => {
  forgetListings()
  history.replaceState(null, '')
  asked.artist.mockReset()
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('scrollBy', vi.fn())
})

afterEach(() => vi.unstubAllGlobals())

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
    let teardown = keepPlace()
    ;(cards()[59] as HTMLElement).click()
    teardown()
    view.unmount()

    render(Artist, { artist: 'placeholder' })
    teardown = keepPlace()
    expect(document.activeElement).toBe(cards()[59])
    expect(document.activeElement?.getAttribute('href')).toBe('#/g/777000060')
    teardown()
  })
})
