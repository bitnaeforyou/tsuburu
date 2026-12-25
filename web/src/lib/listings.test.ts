/// An artist's or a series' loaded pages, kept in the tab, and asked for
/// again in as few answers as the server gives when they are not.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import type { ArtistResponse } from './api'
import { fillTo, forgetListings, keepListing, recallListing } from './listings'

function answer(from: number, limit: number, total: number): ArtistResponse {
  const ids = Array.from({ length: Math.max(0, Math.min(limit, total - from)) }, (_, at) => 777000000 + from + at)
  return { name: 'placeholder', total, ids, following: false, languages: [] }
}

beforeEach(() => forgetListings())
afterEach(() => vi.useRealTimers())

describe('filling a list again', () => {
  test('asks for as many as were loaded, in answers of at most a hundred', async () => {
    const page = vi.fn(async (from: number, limit: number) => answer(from, limit, 1000))
    const found = await fillTo(230, page)
    expect(page.mock.calls).toEqual([
      [0, 100],
      [100, 100],
      [200, 30],
    ])
    expect(found.ids).toHaveLength(230)
    expect(new Set(found.ids).size).toBe(230)
  })

  test('stops where a list that has shrunk ends', async () => {
    const page = vi.fn(async (from: number, limit: number) => answer(from, limit, 60))
    const found = await fillTo(75, page)
    expect(page).toHaveBeenCalledTimes(1)
    expect(found.ids).toHaveLength(60)
  })

  test('stops when an answer adds nothing new', async () => {
    const page = vi.fn(async (_from: number, limit: number) => answer(0, limit, 500))
    const found = await fillTo(150, page)
    expect(page).toHaveBeenCalledTimes(2)
    expect(found.ids).toHaveLength(100)
  })
})

describe('the kept lists', () => {
  test('give back what was loaded', () => {
    keepListing('artist:a:all', { info: answer(0, 25, 90), ids: [1, 2, 3] })
    expect(recallListing('artist:a:all')?.ids).toEqual([1, 2, 3])
    expect(recallListing('artist:b:all')).toBeNull()
  })

  test('keep the six used last', () => {
    for (let at = 0; at < 7; at++) keepListing(`k${at}`, { info: answer(0, 1, 1), ids: [at] })
    expect(recallListing('k0')).toBeNull()
    expect(recallListing('k6')?.ids).toEqual([6])
  })

  test('are asked again once three hours old, counted from the first page', () => {
    vi.useFakeTimers()
    keepListing('k', { info: answer(0, 25, 90), ids: [1] })
    vi.advanceTimersByTime(2 * 60 * 60 * 1000)
    keepListing('k', { info: answer(0, 25, 90), ids: [1, 2] })
    vi.advanceTimersByTime(60 * 60 * 1000)
    expect(recallListing('k')).toBeNull()
  })
})
