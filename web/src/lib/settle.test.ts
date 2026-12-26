import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { settling } from './settle'

beforeEach(() => {
  vi.useFakeTimers()
})

afterEach(() => {
  vi.useRealTimers()
})

test('only the last of a burst runs, once it has been quiet', () => {
  const ran: number[] = []
  const saving = settling(1000)

  saving.later(() => ran.push(1))
  vi.advanceTimersByTime(500)
  saving.later(() => ran.push(2))
  vi.advanceTimersByTime(999)
  expect(ran).toEqual([])
  vi.advanceTimersByTime(1)

  expect(ran).toEqual([2])
})

test('what is waiting runs at once when asked, and only once', () => {
  const ran: number[] = []
  const saving = settling(1000)

  saving.later(() => ran.push(1))
  saving.now()
  vi.advanceTimersByTime(5000)
  saving.now()

  expect(ran).toEqual([1])
})

test('asking with nothing waiting runs nothing', () => {
  const ran: number[] = []
  const saving = settling(1000)

  saving.later(() => ran.push(1))
  vi.advanceTimersByTime(1000)
  saving.now()

  expect(ran).toEqual([1])
})

test('a burst that goes on runs its latest call once the longest wait is up', () => {
  const ran: number[] = []
  const saving = settling(400, { maxWait: 2000 })

  for (let call = 1; call <= 30; call++) {
    saving.later(() => ran.push(call))
    vi.advanceTimersByTime(100)
  }

  // Three seconds of calls 100 ms apart: one run at the two-second mark, and
  // the next burst's deadline counted from the first call after it.
  expect(ran).toEqual([20])
  vi.advanceTimersByTime(400)
  expect(ran).toEqual([20, 30])
})

test('without a longest wait, a burst runs nothing until it stops', () => {
  const ran: number[] = []
  const saving = settling(400)

  for (let call = 1; call <= 30; call++) {
    saving.later(() => ran.push(call))
    vi.advanceTimersByTime(100)
  }

  expect(ran).toEqual([])
  vi.advanceTimersByTime(300)
  expect(ran).toEqual([30])
})
