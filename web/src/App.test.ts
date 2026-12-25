/// Which screens keep their list's place, once per history entry: every list,
/// and neither a work, its reader pages nor the settings, whose entries keep
/// the browser's own scroll restoration as they did before lists kept theirs.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { render, waitFor } from '@testing-library/svelte'
import App from './App.svelte'

const kept = vi.hoisted(() => ({ calls: [] as { returnFocus: boolean }[], teardowns: 0 }))

vi.mock('./lib/place', async (original) => {
  const actual = await original<typeof import('./lib/place')>()
  return {
    ...actual,
    keepPlace: (options: { returnFocus: boolean }) => {
      kept.calls.push(options)
      const stop = actual.keepPlace(options)
      return () => {
        kept.teardowns++
        stop()
      }
    },
  }
})
vi.mock('./lib/meaning', async (original) => ({
  ...(await original<typeof import('./lib/meaning')>()),
  stopHiddenModel: async () => {},
}))
vi.mock('./routes/Search.svelte', () => ({ default: () => {} }))
vi.mock('./routes/Gallery.svelte', () => ({ default: () => {} }))
vi.mock('./routes/Favorites.svelte', () => ({ default: () => {} }))
vi.mock('./routes/History.svelte', () => ({ default: () => {} }))
vi.mock('./routes/Settings.svelte', () => ({ default: () => {} }))
vi.mock('./routes/Artist.svelte', () => ({ default: () => {} }))
vi.mock('./routes/Downloads.svelte', () => ({ default: () => {} }))
vi.mock('./routes/Keyword.svelte', () => ({ default: () => {} }))

/// Moves to `hash` the way a link or the back button does: the address
/// changes, then the screen hears of it.
async function to(hash: string) {
  history.pushState(null, '', hash)
  dispatchEvent(new HashChangeEvent('hashchange'))
  await Promise.resolve()
}

beforeEach(() => {
  localStorage.setItem('tsuburu.age', 'ok')
  history.replaceState(null, '', '#/history')
  history.scrollRestoration = 'auto'
  kept.calls = []
  kept.teardowns = 0
})

afterEach(() => {
  localStorage.clear()
  history.replaceState(null, '', '#/')
})

describe('the place of a list', () => {
  test('is kept on the screen the page loads on, without taking focus', () => {
    render(App)
    expect(kept.calls).toEqual([{ returnFocus: false }])
    expect(history.scrollRestoration).toBe('manual')
  })

  test("is not kept on a work or its reader's pages, which restore their own scroll", async () => {
    render(App)
    await to('#/g/777000001')
    await waitFor(() => expect(kept.teardowns).toBe(1))
    expect(history.scrollRestoration).toBe('auto')
    await to('#/g/777000001?p=3')
    expect(history.scrollRestoration).toBe('auto')
    expect(kept.calls).toHaveLength(1)
  })

  test('nor on the settings', async () => {
    render(App)
    await to('#/settings')
    await waitFor(() => expect(history.scrollRestoration).toBe('auto'))
    expect(kept.calls).toHaveLength(1)
  })

  test('is kept once per entry, and puts focus back on the way back to one', async () => {
    render(App)
    await to('#/g/777000001')
    await to('#/artist/placeholder')
    await waitFor(() => expect(kept.calls).toHaveLength(2))
    await to('#/history')
    await waitFor(() => expect(kept.calls).toHaveLength(3))
    expect(kept.calls).toEqual([{ returnFocus: false }, { returnFocus: true }, { returnFocus: true }])
    expect(kept.teardowns).toBe(2)
    expect(history.scrollRestoration).toBe('manual')
  })
})
