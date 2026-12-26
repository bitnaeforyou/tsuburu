/// The app keeps a list's place per history entry: it starts keeping it on
/// each list's entry, hands scroll restoration to the browser on a work's,
/// and on the way back to the list puts focus on the card that was opened.

import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { render, waitFor } from '@testing-library/svelte'
import App from './App.svelte'

vi.mock('./routes/Favorites.svelte', async () => await import('./testing/ListStub.svelte'))
vi.mock('./routes/Gallery.svelte', () => ({ default: () => {} }))
vi.mock('./lib/meaning', async (original) => ({
  ...(await original<typeof import('./lib/meaning')>()),
  stopHiddenModel: async () => {},
}))

const card = (id: number) => document.querySelector<HTMLElement>(`main a[href="#/g/${id}"]`)

beforeEach(() => {
  localStorage.setItem('tsuburu.age', 'ok')
  history.replaceState(null, '', '#/favorites')
  history.scrollRestoration = 'auto'
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('scrollBy', vi.fn())
})

afterEach(() => {
  localStorage.clear()
  history.replaceState(null, '', '#/')
  vi.unstubAllGlobals()
})

test('a work opened from a list and Back again: the list entry keeps its place and focus comes back', async () => {
  render(App)
  await waitFor(() => expect(card(777000002)).not.toBeNull())
  expect(history.scrollRestoration).toBe('manual')

  card(777000002)!.click()
  await waitFor(() => expect(location.hash).toBe('#/g/777000002'))
  await waitFor(() => expect(card(777000002)).toBeNull())
  expect(history.scrollRestoration).toBe('auto')

  history.back()
  await waitFor(() => expect(location.hash).toBe('#/favorites'))
  await waitFor(() => expect(document.activeElement).toBe(card(777000002)))
  expect(history.scrollRestoration).toBe('manual')
  expect(history.state.tsuburuPlace.at.href).toBe('#/g/777000002')
})
