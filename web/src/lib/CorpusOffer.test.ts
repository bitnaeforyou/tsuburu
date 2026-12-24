/// Why the corpus was not fetched: a refusal the server names is said in the
/// reader's language, anything else in the server's own words.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render } from '@testing-library/svelte'
import { t } from './i18n.svelte'
import type { CorpusState } from './api'
import CorpusOffer from './CorpusOffer.svelte'

const answer = vi.hoisted(() => ({ state: null as CorpusState | null, fetched: 0, looked: 0 }))

vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  corpusState: async () => {
    answer.looked += 1
    return answer.state
  },
  fetchCorpus: async () => {
    answer.fetched += 1
    answer.state = fetching(0)
    return answer.state
  },
}))

function fetching(works: number): CorpusState {
  return { available: true, state: 'fetching', works, bytes_done: 1, bytes_total: 10, seconds: 1 }
}

beforeEach(() => {
  localStorage.clear()
  answer.fetched = 0
  answer.looked = 0
})

function failed(error: string, code?: string): CorpusState {
  return { available: true, state: 'failed', error, ...(code ? { code } : {}) }
}

describe('a corpus that was not fetched', () => {
  test.each([
    ['corpus_no_list', 'error.code.corpus_no_list'],
    ['corpus_not_ours', 'error.code.corpus_not_ours'],
    ['corpus_incomplete', 'error.code.corpus_incomplete'],
  ] as const)('says why when the server names it (%s)', async (code, key) => {
    answer.state = failed('the server said this in English', code)
    const screen = render(CorpusOffer, { standing: true })
    expect(await screen.findByText(t(key))).toBeInTheDocument()
    expect(screen.queryByText(/the server said this in English/)).toBeNull()
  })

  test('falls back to what the server said when there is no name for it', async () => {
    answer.state = failed('could not reach the corpus')
    const screen = render(CorpusOffer, { standing: true })
    const said = t('corpus.failed', { error: 'could not reach the corpus' })
    expect(await screen.findByText(said)).toBeInTheDocument()
  })

  test('falls back to what the server said for a name it has no words for', async () => {
    answer.state = failed('something new', 'corpus_from_the_future')
    const screen = render(CorpusOffer, { standing: true })
    expect(await screen.findByText(t('corpus.failed', { error: 'something new' }))).toBeInTheDocument()
  })
})

const ASKED = 'tsuburu.corpus.asked'
const idle: CorpusState = { available: true, state: 'idle', taken: 0 }

describe('the asked offer', () => {
  afterEach(() => {
    vi.useRealTimers()
  })

  test('goes on showing the fetch it started, and says when dialogue arrives', async () => {
    vi.useFakeTimers()
    answer.state = idle
    const onready = vi.fn()
    const screen = render(CorpusOffer, { ask: true, onready })
    await vi.advanceTimersByTimeAsync(0)
    await fireEvent.click(screen.getByRole('button', { name: t('corpus.get') }))
    expect(localStorage.getItem(ASKED)).toBe('yes')
    await vi.advanceTimersByTimeAsync(1000)
    expect(screen.getByRole('button', { name: t('corpus.background') })).toBeInTheDocument()
    expect(onready).not.toHaveBeenCalled()

    answer.state = fetching(40)
    await vi.advanceTimersByTimeAsync(1000)
    expect(onready).toHaveBeenCalledTimes(1)

    answer.state = { available: true, state: 'ready', works: 110000, taken: 3 }
    await vi.advanceTimersByTimeAsync(1000)
    expect(onready).toHaveBeenCalledTimes(2)
  })

  test('asks how a fetch is going once a second, not back to back', async () => {
    vi.useFakeTimers()
    answer.state = fetching(10)
    render(CorpusOffer, { onready: () => {} })
    await vi.advanceTimersByTimeAsync(0)
    const first = answer.looked
    answer.state = fetching(20)
    await vi.advanceTimersByTimeAsync(3000)
    expect(answer.looked - first).toBeLessThanOrEqual(3)
    expect(answer.looked - first).toBeGreaterThanOrEqual(2)
  })

  test('is not asked again after an earlier answer', async () => {
    localStorage.setItem(ASKED, 'yes')
    answer.state = idle
    let offering = true
    const screen = render(CorpusOffer, {
      ask: true,
      get offering() {
        return offering
      },
      set offering(value: boolean) {
        offering = value
      },
    })
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(screen.queryByRole('button', { name: t('corpus.get') })).toBeNull()
    expect(offering).toBe(false)
  })

  test('says whether it is offering, for a screen that points at it', async () => {
    answer.state = idle
    let offering = false
    const screen = render(CorpusOffer, {
      get offering() {
        return offering
      },
      set offering(value: boolean) {
        offering = value
      },
    })
    await screen.findByRole('button', { name: t('corpus.get') })
    expect(offering).toBe(true)
  })
})
