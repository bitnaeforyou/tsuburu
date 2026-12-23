/// Why the corpus was not fetched: a refusal the server names is said in the
/// reader's language, anything else in the server's own words.

import { beforeEach, describe, expect, test, vi } from 'vitest'
import { render } from '@testing-library/svelte'
import { t } from './i18n.svelte'
import type { CorpusState } from './api'
import CorpusOffer from './CorpusOffer.svelte'

const answer = vi.hoisted(() => ({ state: null as CorpusState | null }))

vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  corpusState: async () => answer.state,
}))

beforeEach(() => {
  localStorage.clear()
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
