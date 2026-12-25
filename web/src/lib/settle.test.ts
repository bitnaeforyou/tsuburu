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
