/// The one time the reader is told that reading builds the dialogue index.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { render } from '@testing-library/svelte'
import { t } from './i18n.svelte'
import type { DialogueStatus } from './api'
import ReadHint, { READ_HINT_SHOWN, SHOWN_MS } from './ReadHint.svelte'

const server = vi.hoisted(() => ({
  status: null as unknown as DialogueStatus,
  asked: 0,
  stored: 0,
  fails: false,
}))

vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  dialogueStatus: async () => {
    server.asked += 1
    if (server.fails) throw new Error('busy')
    return server.status
  },
  stored: async () => {
    server.stored += 1
    return { items: [], total: 0, bytes: 0, vectors: 0 }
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

let visibility: DocumentVisibilityState = 'visible'

beforeEach(() => {
  vi.useFakeTimers()
  localStorage.clear()
  sessionStorage.clear()
  server.status = { supported: true, recognition: true, settings: settings(true) }
  server.asked = 0
  server.stored = 0
  server.fails = false
  visibility = 'visible'
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility)
})

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
})

const hint = () => t('reader.dialogueRead')

describe('the reader hint', () => {
  test('says so where the pages read here are recognised, and remembers it was said', async () => {
    const screen = render(ReadHint)
    await vi.advanceTimersByTimeAsync(0)
    expect(screen.getByRole('status')).toHaveTextContent(hint())
    expect(localStorage.getItem(READ_HINT_SHOWN)).toBe('yes')
  })

  test('asks the status once and never scans the store', async () => {
    const screen = render(ReadHint)
    await vi.advanceTimersByTimeAsync(SHOWN_MS * 30)
    screen.rerender({})
    await vi.advanceTimersByTimeAsync(SHOWN_MS * 30)
    expect(server.asked).toBe(1)
    expect(server.stored).toBe(0)
  })

  test('gets out of the way by itself', async () => {
    const screen = render(ReadHint)
    await vi.advanceTimersByTimeAsync(0)
    expect(screen.getByRole('status')).toHaveTextContent(hint())
    await vi.advanceTimersByTimeAsync(SHOWN_MS)
    expect(screen.getByRole('status')).toHaveTextContent('')
  })

  test('is said only once, and renders nothing after', async () => {
    localStorage.setItem(READ_HINT_SHOWN, 'yes')
    const screen = render(ReadHint)
    await vi.advanceTimersByTimeAsync(SHOWN_MS)
    expect(screen.queryByRole('status')).toBeNull()
    expect(server.asked).toBe(0)
  })

  test('leaving before the status answers says nothing and spends nothing', async () => {
    const screen = render(ReadHint)
    screen.unmount()
    await vi.advanceTimersByTimeAsync(SHOWN_MS)
    expect(localStorage.getItem(READ_HINT_SHOWN)).toBeNull()
  })

  test('waits for a window in the background to come back before it is spent', async () => {
    visibility = 'hidden'
    const screen = render(ReadHint)
    await vi.advanceTimersByTimeAsync(0)
    expect(screen.getByRole('status')).toHaveTextContent('')
    expect(localStorage.getItem(READ_HINT_SHOWN)).toBeNull()
    visibility = 'visible'
    document.dispatchEvent(new Event('visibilitychange'))
    await vi.advanceTimersByTimeAsync(0)
    expect(screen.getByRole('status')).toHaveTextContent(hint())
    expect(localStorage.getItem(READ_HINT_SHOWN)).toBe('yes')
  })

  test('leaving while the window is in the background spends nothing later', async () => {
    visibility = 'hidden'
    const screen = render(ReadHint)
    await vi.advanceTimersByTimeAsync(0)
    screen.unmount()
    visibility = 'visible'
    document.dispatchEvent(new Event('visibilitychange'))
    await vi.advanceTimersByTimeAsync(0)
    expect(localStorage.getItem(READ_HINT_SHOWN)).toBeNull()
  })

  test.each([
    ['this device cannot read pages', { supported: true, recognition: false }],
    ['reading is switched off', { supported: true, recognition: true, settings: settings(false) }],
  ])('says nothing when %s', async (_name, status) => {
    server.status = status as DialogueStatus
    const screen = render(ReadHint)
    await vi.advanceTimersByTimeAsync(SHOWN_MS)
    expect(screen.getByRole('status')).toHaveTextContent('')
    expect(localStorage.getItem(READ_HINT_SHOWN)).toBeNull()
  })

  test.each([
    ['this device cannot read pages', { supported: true, recognition: false }],
    ['reading is switched off', { supported: true, recognition: true, settings: settings(false) }],
  ])('asks once a visit when %s, not on every reader open', async (_name, status) => {
    server.status = status as DialogueStatus
    render(ReadHint).unmount()
    await vi.advanceTimersByTimeAsync(0)
    const again = render(ReadHint)
    await vi.advanceTimersByTimeAsync(SHOWN_MS)
    expect(server.asked).toBe(1)
    expect(again.queryByRole('status')).toBeNull()
  })

  test('a status that could not be read is asked again on the next open', async () => {
    server.fails = true
    render(ReadHint).unmount()
    await vi.advanceTimersByTimeAsync(0)
    server.fails = false
    const again = render(ReadHint)
    await vi.advanceTimersByTimeAsync(0)
    expect(again.getByRole('status')).toHaveTextContent(hint())
  })
})
