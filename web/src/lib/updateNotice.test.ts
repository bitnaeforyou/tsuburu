/// The dot on the Settings tab: shown once a newer version is found, and
/// asked for again only while the check at start is still out.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import type { UpdateState } from './api'

const server = vi.hoisted(() => ({
  answers: [] as Array<Partial<UpdateState> | Error>,
  asked: 0,
}))

vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  updateState: async () => {
    server.asked += 1
    const next = server.answers.length > 1 ? server.answers.shift()! : server.answers[0]
    if (next instanceof Error) throw next
    return { here: '0.6.18', published: true, platform: 'android', ...next }
  },
}))

const base: UpdateState = {
  state: 'idle',
  here: '0.6.18',
  published: true,
  platform: 'windows',
  check_at_start: true,
}

async function fresh() {
  vi.resetModules()
  return import('./updateNotice.svelte')
}

beforeEach(() => {
  vi.useFakeTimers()
  server.answers = []
  server.asked = 0
})

afterEach(() => {
  vi.useRealTimers()
})

describe('offersUpdate', () => {
  test('a found update, or one waiting on the install permission, is offered', async () => {
    const { offersUpdate } = await fresh()
    expect(offersUpdate({ ...base, state: 'found', version: '0.7.0' })).toBe(true)
    expect(offersUpdate({ ...base, state: 'blocked', version: '0.7.0' })).toBe(true)
  })

  test('nothing else is', async () => {
    const { offersUpdate } = await fresh()
    for (const state of ['idle', 'checking', 'current', 'check_failed', 'fetching', 'ready', 'failed'] as const) {
      expect(offersUpdate({ ...base, state }), state).toBe(false)
    }
  })

  test('a container is never offered one: its update button cannot work there', async () => {
    const { offersUpdate } = await fresh()
    expect(offersUpdate({ ...base, state: 'found', platform: 'container' })).toBe(false)
  })
})

describe('watchForUpdate', () => {
  test('keeps asking while the check is out, then stops', async () => {
    const notice = await fresh()
    server.answers = [{ state: 'checking' }, { state: 'checking' }, { state: 'found', version: '0.7.0' }]
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(0)
    expect(notice.updateOffered()).toBe(false)
    await vi.advanceTimersByTimeAsync(notice.UPDATE_POLL_MS * 2)
    expect(notice.updateOffered()).toBe(true)
    expect(server.asked).toBe(3)
    await vi.advanceTimersByTimeAsync(notice.UPDATE_POLL_MS * 10)
    expect(server.asked).toBe(3)
  })

  test('asks once when nothing is out', async () => {
    const notice = await fresh()
    server.answers = [{ state: 'current' }]
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_POLL_MS * 10)
    expect(server.asked).toBe(1)
    expect(notice.updateOffered()).toBe(false)
  })

  test('a second watcher while one is asking adds no requests', async () => {
    const notice = await fresh()
    server.answers = [{ state: 'checking' }, { state: 'current' }]
    notice.watchForUpdate()
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_POLL_MS * 10)
    expect(server.asked).toBe(2)
  })

  test('a question that fails shows nothing, and the next screen asks again', async () => {
    const notice = await fresh()
    server.answers = [new Error('offline'), { state: 'found', version: '0.7.0' }]
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_POLL_MS * 10)
    expect(notice.updateOffered()).toBe(false)
    expect(server.asked).toBe(1)
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(0)
    expect(notice.updateOffered()).toBe(true)
  })

  test('a check that got no answer is asked about once more, after the start check retries', async () => {
    const notice = await fresh()
    server.answers = [{ state: 'check_failed', reason: 'network' }, { state: 'found', version: '0.7.0' }]
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(0)
    expect(server.asked).toBe(1)
    expect(notice.updateOffered()).toBe(false)
    await vi.advanceTimersByTimeAsync(notice.UPDATE_RETRY_MS - 1)
    expect(server.asked).toBe(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(server.asked).toBe(2)
    expect(notice.updateOffered()).toBe(true)
  })

  test('the extra question is asked only once', async () => {
    const notice = await fresh()
    server.answers = [{ state: 'check_failed', reason: 'network' }]
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_RETRY_MS * 10)
    expect(server.asked).toBe(2)
  })

  test('the extra question is asked once per start, not once per screen', async () => {
    const notice = await fresh()
    server.answers = [{ state: 'check_failed', reason: 'network' }]
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_RETRY_MS * 2)
    expect(server.asked).toBe(2)
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_RETRY_MS * 10)
    expect(server.asked).toBe(3)
  })

  test('a screen that goes away takes its pending question with it', async () => {
    const notice = await fresh()
    server.answers = [{ state: 'checking' }]
    const stop = notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(0)
    expect(server.asked).toBe(1)
    stop()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_POLL_MS * 10)
    expect(server.asked).toBe(1)
  })

  test('an extra question cancelled with its screen is still asked by the next one', async () => {
    const notice = await fresh()
    server.answers = [{ state: 'check_failed', reason: 'network' }]
    const stop = notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(0)
    stop()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_RETRY_MS * 2)
    expect(server.asked).toBe(1)
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_RETRY_MS * 2)
    expect(server.asked).toBe(3)
  })

  test('the watch goes on while another screen still shows the dot', async () => {
    const notice = await fresh()
    server.answers = [{ state: 'checking' }, { state: 'checking' }, { state: 'current' }]
    const stopFirst = notice.watchForUpdate()
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(0)
    stopFirst()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_POLL_MS * 10)
    expect(server.asked).toBe(3)
  })

  test('the retry still being out is waited for, and then it stops', async () => {
    const notice = await fresh()
    server.answers = [
      { state: 'check_failed', reason: 'network' },
      { state: 'checking' },
      { state: 'check_failed', reason: 'network' },
    ]
    notice.watchForUpdate()
    await vi.advanceTimersByTimeAsync(notice.UPDATE_RETRY_MS + notice.UPDATE_POLL_MS)
    expect(server.asked).toBe(3)
    await vi.advanceTimersByTimeAsync(notice.UPDATE_RETRY_MS * 10)
    expect(server.asked).toBe(3)
  })

  test('what Settings hears is shown at once', async () => {
    const notice = await fresh()
    notice.noteUpdate({ ...base, state: 'found', version: '0.7.0' })
    expect(notice.updateOffered()).toBe(true)
    notice.noteUpdate({ ...base, state: 'ready', version: '0.7.0' })
    expect(notice.updateOffered()).toBe(false)
  })
})
