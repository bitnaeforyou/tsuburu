/// The one time the reader is told that reading builds the dialogue index.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { render } from '@testing-library/svelte'
import { t } from './i18n.svelte'
import type { DialogueStatus, Stored } from './api'
import ReadHint, { READ_HINT_SHOWN, POLL_MS } from './ReadHint.svelte'

const server = vi.hoisted(() => ({
  status: null as unknown as DialogueStatus,
  stored: [] as Stored[],
  asked: 0,
}))

vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  dialogueStatus: async () => server.status,
  stored: async () => {
    server.asked += 1
    return { items: server.stored, total: server.stored.length, bytes: 0, vectors: 0 }
  },
}))

const settings = (readIndexing: boolean) => ({
  enabled: false,
  language: 'all',
  kinds: [],
  bytes_per_second: 0,
  reindex_imported: false,
  read_indexing: readIndexing,
})

const row = (id: number, pages: number): Stored => ({
  id,
  pages,
  lines: pages * 3,
  bytes: 0,
  finished_at: 1,
  from_reading: true,
  imported: false,
})

beforeEach(() => {
  vi.useFakeTimers()
  localStorage.clear()
  server.status = { supported: true, recognition: true, settings: settings(true) }
  server.stored = []
  server.asked = 0
})

afterEach(() => {
  vi.useRealTimers()
})

const hint = () => t('reader.dialogueRead')

describe('the reader hint', () => {
  test('says so once a page of this work has been read', async () => {
    const screen = render(ReadHint, { id: 42 })
    await vi.advanceTimersByTimeAsync(POLL_MS)
    expect(screen.getByRole('status')).toHaveTextContent('')
    server.stored = [row(42, 1)]
    await vi.advanceTimersByTimeAsync(POLL_MS)
    expect(screen.getByRole('status')).toHaveTextContent(hint())
    expect(localStorage.getItem(READ_HINT_SHOWN)).toBe('yes')
  })

  test('does not take a page read before for one read now', async () => {
    server.stored = [row(42, 3)]
    const screen = render(ReadHint, { id: 42 })
    await vi.advanceTimersByTimeAsync(POLL_MS * 3)
    expect(screen.getByRole('status')).toHaveTextContent('')
    server.stored = [row(42, 4)]
    await vi.advanceTimersByTimeAsync(POLL_MS)
    expect(screen.getByRole('status')).toHaveTextContent(hint())
  })

  test('does not take another work for this one', async () => {
    const screen = render(ReadHint, { id: 42 })
    server.stored = [row(7, 2)]
    await vi.advanceTimersByTimeAsync(POLL_MS * 3)
    expect(screen.getByRole('status')).toHaveTextContent('')
  })

  test('is said only once', async () => {
    localStorage.setItem(READ_HINT_SHOWN, 'yes')
    server.stored = []
    const screen = render(ReadHint, { id: 42 })
    server.stored = [row(42, 1)]
    await vi.advanceTimersByTimeAsync(POLL_MS * 3)
    expect(screen.getByRole('status')).toHaveTextContent('')
    expect(server.asked).toBe(0)
  })

  test.each([
    ['this device cannot read pages', { supported: true, recognition: false }],
    ['reading is switched off', { supported: true, recognition: true, settings: settings(false) }],
  ])('asks nothing when %s', async (_name, status) => {
    server.status = status as DialogueStatus
    render(ReadHint, { id: 42 })
    await vi.advanceTimersByTimeAsync(POLL_MS * 3)
    expect(server.asked).toBe(0)
  })
})
