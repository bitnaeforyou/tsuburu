/// A backup is only worth having if it reads back, so these check the file
/// both ways and what happens to a file that has been damaged.

import { tick } from 'svelte'
import { describe, expect, test, vi } from 'vitest'
import { fireEvent, render } from '@testing-library/svelte'
import type { Favorite, HistoryEntry } from './api'
import Backup from './Backup.svelte'
import { t } from './i18n.svelte'
import {
  checkSize,
  gather,
  MAX_FILE_BYTES,
  MAX_RECORDS,
  nameFor,
  NotABackup,
  pack,
  restore,
  TooBig,
  unpack,
  VERSION,
  type Restorer,
} from './backup'

const historyAnswer = vi.hoisted(() => ({ fails: false }))

/// What the settings screen's backup section reads, for the tests that
/// render it; the rest of this file passes its sources in directly.
vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  handoffState: async () => ({ handoff: 'share' }),
  handOverFile: async () => ({ handoff: 'share' }),
  favorites: async () => ({ items: [] }),
  followedArtists: async () => [],
  history: async () => {
    if (historyAnswer.fails) throw new Error('reading history (history.redb): unavailable')
    return { items: [] }
  },
  traces: async () => {
    if (historyAnswer.fails) throw new Error('reading history (history.redb): unavailable')
    return { searches: [], results: [], scroll: [] }
  },
}))

const work = (id: number): Favorite => ({
  id,
  title: `Work ${id}`,
  language: 'korean',
  kind: 'manga',
  pages: 20,
  thumbnail_hash: `hash${id}`,
  added_at: 1700000000,
})

const read = (id: number, page: number): HistoryEntry => ({
  ...work(id),
  last_seen_at: 1700000001,
  last_page: page,
})

function fake(): Restorer & { calls: string[] } {
  const calls: string[] = []
  return {
    calls,
    favorite: async (id) => void calls.push(`favorite:${id}`),
    follow: async (name) => void calls.push(`follow:${name}`),
    progress: async (id, page) => void calls.push(`progress:${id}:${page}`),
    searches: async (searches) => void calls.push(`searches:${searches.join(',')}`),
  }
}

describe('the file', () => {
  test('is named for the day it was made', () => {
    expect(nameFor(new Date('2026-09-12T04:00:00Z'))).toBe('tsuburu-2026-09-12.json')
  })

  test('reads back exactly as it was written', () => {
    const made = pack([work(1), work(2)], ['tessaly', 'orrinel'], [read(3, 7)], ['korean', 'yuri'])
    expect(unpack(JSON.stringify(made))).toEqual(made)
    expect(made.tsuburu).toBe(VERSION)
  })
})

describe('gathering a backup', () => {
  const sources = {
    favorites: async () => ({ items: [work(1)] }),
    artists: async () => [{ name: 'tessaly' }],
    history: async () => ({ items: [read(3, 7)] }),
    traces: async () => ({ searches: ['korean'] }),
  }

  test('holds everything that could be read', async () => {
    const { backup, historyLeftOut } = await gather(sources)
    expect(backup.favorites).toEqual([work(1)])
    expect(backup.artists).toEqual(['tessaly'])
    expect(backup.history).toEqual([read(3, 7)])
    expect(backup.searches).toEqual(['korean'])
    expect(historyLeftOut).toBe(false)
  })

  test('leaves the recent searches out with the history, and says so', async () => {
    const { backup, historyLeftOut } = await gather({
      ...sources,
      traces: () => Promise.reject(new Error('reading history (history.redb): unavailable')),
    })
    expect(backup.history).toEqual([read(3, 7)])
    expect(backup.searches).toEqual([])
    expect(historyLeftOut).toBe(true)
  })

  test('keeps the rest and says so when the history cannot be read', async () => {
    const { backup, historyLeftOut } = await gather({
      ...sources,
      history: () => Promise.reject(new Error('reading history (history.redb): unavailable')),
    })
    expect(backup.favorites).toEqual([work(1)])
    expect(backup.artists).toEqual(['tessaly'])
    expect(backup.history).toEqual([])
    expect(historyLeftOut).toBe(true)
  })

  test('still fails when the favorites cannot be read', async () => {
    await expect(
      gather({ ...sources, favorites: () => Promise.reject(new Error('down')) }),
    ).rejects.toThrow('down')
  })
})

describe('a file far larger than any library', () => {
  test('is refused by its size before it is read', () => {
    expect(() => checkSize(MAX_FILE_BYTES + 1)).toThrow(TooBig)
    expect(() => checkSize(MAX_FILE_BYTES)).not.toThrow()
  })

  test('is refused when it holds more records than any library has', () => {
    const many = {
      tsuburu: VERSION,
      favorites: Array.from({ length: MAX_RECORDS - 1 }, (_, i) => ({ id: i })),
      artists: ['a', 'b'],
    }
    expect(() => unpack(JSON.stringify(many))).toThrow(TooBig)
    many.artists = ['a']
    expect(unpack(JSON.stringify(many)).favorites).toHaveLength(MAX_RECORDS - 1)
  })
})

describe('a file that is not one', () => {
  test('is refused rather than half read', () => {
    expect(() => unpack('not json')).toThrow(NotABackup)
    expect(() => unpack('[]')).toThrow(NotABackup)
    expect(() => unpack('{"favorites":[]}')).toThrow(NotABackup)
  })

  test('from a newer tsuburu is refused, not guessed at', () => {
    expect(() => unpack(JSON.stringify({ tsuburu: VERSION + 1 }))).toThrow(NotABackup)
  })

  test('missing everything restores nothing rather than failing', () => {
    const empty = unpack(JSON.stringify({ tsuburu: VERSION }))
    expect(empty).toEqual({
      tsuburu: VERSION,
      exported: '',
      favorites: [],
      artists: [],
      history: [],
      searches: [],
    })
  })

  test('keeps the records that survive and drops the rest', () => {
    const damaged = unpack(
      JSON.stringify({
        tsuburu: VERSION,
        favorites: [work(1), { title: 'no id' }, null, 7],
        artists: ['tessaly', '', 3, null],
        history: [read(2, -5), { id: 3 }],
        searches: ['korean', '', 4, null],
      }),
    )
    expect(damaged.searches).toEqual(['korean'])
    expect(damaged.favorites.map((f) => f.id)).toEqual([1])
    expect(damaged.artists).toEqual(['tessaly'])
    expect(damaged.history.map((h) => [h.id, h.last_page])).toEqual([
      [2, 0],
      [3, 0],
    ])
  })
})

describe('putting it back', () => {
  test('asks for every favorite, artist and page', async () => {
    const into = fake()
    const result = await restore(
      pack([work(1), work(2)], ['tessaly'], [read(3, 7), read(4, 0)]),
      into,
    )

    expect(result).toEqual({ done: 5, failed: 0 })
    expect(into.calls.sort()).toEqual(
      ['favorite:1', 'favorite:2', 'follow:tessaly', 'progress:3:7', 'progress:4:0'].sort(),
    )
  })

  test('one the server refuses does not stop the others', async () => {
    const into = fake()
    into.favorite = vi.fn(async (id: number) => {
      if (id === 1) throw new Error('refused')
      into.calls.push(`favorite:${id}`)
    })

    const result = await restore(pack([work(1), work(2)], [], [read(3, 1)]), into)

    expect(result).toEqual({ done: 3, failed: 1 })
    expect(into.calls).toContain('favorite:2')
    expect(into.calls).toContain('progress:3:1')
  })

  test('says how far along it is', async () => {
    const seen: number[] = []
    await restore(pack([work(1), work(2)], ['a'], []), fake(), (done, total) => {
      expect(total).toBe(3)
      seen.push(done)
    })
    expect(seen).toEqual([1, 2, 3])
  })

  test('puts the recent searches back as one request', async () => {
    const into = fake()
    const result = await restore(pack([work(1)], [], [], ['korean', 'yuri']), into)
    expect(result).toEqual({ done: 2, failed: 0 })
    expect(into.calls).toContain('searches:korean,yuri')
  })

  test('a file made before recent searches were kept asks for none', async () => {
    const into = fake()
    const old = unpack(JSON.stringify({ tsuburu: VERSION, favorites: [work(1)] }))
    await restore(old, into)
    expect(into.calls).toEqual(['favorite:1'])
  })

  test('an empty backup is not an error', async () => {
    expect(await restore(pack([], [], []), fake())).toEqual({ done: 0, failed: 0 })
  })
})

describe('sending a backup from the settings screen', () => {
  const sent = () => t('backup.sent', { works: 0, artists: 0, read: 0 })

  async function send(historyFails: boolean) {
    historyAnswer.fails = historyFails
    const screen = render(Backup)
    await tick()
    await fireEvent.click(await screen.findByRole('button', { name: t('backup.send') }))
    await screen.findByText(sent())
    return screen
  }

  test('says the history was left out on a warning line of its own', async () => {
    const screen = await send(true)

    const note = screen.getByText(sent())
    expect(note.textContent).toBe(sent())
    const warning = screen.getByText(t('backup.withoutHistory'))
    expect(warning).toHaveClass('bad')
    expect(warning).not.toBe(note)
  })

  test('has no warning when the history was read', async () => {
    const screen = await send(false)

    expect(screen.queryByText(t('backup.withoutHistory'))).toBeNull()
  })
})
