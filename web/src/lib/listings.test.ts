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

  test('asks from where the server list got to, not from how many were new', async () => {
    // The list moved up by one between answers: the first work of the
    // second answer was already the last of the first.
    const page = vi.fn(async (from: number, limit: number) => answer(from === 0 ? 0 : from - 1, limit, 1000))
    const found = await fillTo(150, page)
    expect(page.mock.calls).toEqual([
      [0, 100],
      [100, 50],
      [150, 1],
    ])
    expect(found.ids).toHaveLength(150)
    expect(found.offset).toBe(151)
  })

  test('keeps what came before an answer failed, and says why it stopped', async () => {
    const down = new Error('offline')
    const page = vi.fn(async (from: number, limit: number) => {
      if (from >= 100) throw down
      return answer(from, limit, 1000)
    })
    const found = await fillTo(150, page)
    expect(found.ids).toHaveLength(100)
    expect(found.offset).toBe(100)
    expect(found.failure).toBe(down)
  })

  test('tried again, asks only for the rest', async () => {
    const page = vi.fn(async (from: number, limit: number) => answer(from, limit, 1000))
    const first = await fillTo(100, page)
    page.mockClear()
    const found = await fillTo(150, page, first)
    expect(page.mock.calls).toEqual([[100, 50]])
    expect(found.ids).toHaveLength(150)
    expect(found.failure).toBeUndefined()
  })

  test('a failure before anything came is thrown', async () => {
    await expect(fillTo(75, async () => Promise.reject(new Error('offline')))).rejects.toThrow('offline')
  })
})

describe('the kept lists', () => {
  test('give back what was loaded', () => {
    keepListing('artist:a:all', { info: answer(0, 25, 90), ids: [1, 2, 3], offset: 3 })
    expect(recallListing('artist:a:all')?.ids).toEqual([1, 2, 3])
    expect(recallListing('artist:b:all')).toBeNull()
  })

  test('keep the six used last', () => {
    for (let at = 0; at < 7; at++) keepListing(`k${at}`, { info: answer(0, 1, 1), ids: [at], offset: 1 })
    expect(recallListing('k0')).toBeNull()
    expect(recallListing('k6')?.ids).toEqual([6])
  })

  test('are asked again once three hours old, counted from the first page', () => {
    vi.useFakeTimers()
    keepListing('k', { info: answer(0, 25, 90), ids: [1], offset: 1 })
    vi.advanceTimersByTime(2 * 60 * 60 * 1000)
    keepListing('k', { info: answer(0, 25, 90), ids: [1, 2], offset: 2 })
    vi.advanceTimersByTime(60 * 60 * 1000)
    expect(recallListing('k')).toBeNull()
  })
})
