/// The order a search is asked in, and where the reader can change it.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render, waitFor } from '@testing-library/svelte'
import { i18n, number, t } from '../lib/i18n.svelte'
import { pickedThisVisit, preferred, remember } from '../lib/preferences'
import { forget } from '../lib/results.svelte'
import { defaultSearch, parse, type SearchState } from '../lib/router'
import { FIRST_RUN_OVER } from '../lib/firstRun'
import { byTouch } from '../lib/reader.svelte'
import { built, stub } from '../testing/CorpusOfferStub.svelte'
import Search from './Search.svelte'
import { ApiError } from '../lib/api'
import type * as api from '../lib/api'

const asked = vi.hoisted(() => ({ search: vi.fn(), dialogue: vi.fn(), local: vi.fn(), meaning: vi.fn() }))
const index = vi.hoisted(() => ({
  done: 5,
  recognition: true,
  status: 'answers' as 'answers' | 'pending' | 'fails',
}))

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/SearchBar.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', () => ({ default: () => {} }))
vi.mock('../lib/CorpusOffer.svelte', async () => await import('../testing/CorpusOfferStub.svelte'))
vi.mock('../lib/FirstRun.svelte', async () => await import('../testing/FirstRunStub.svelte'))
vi.mock('../lib/DialogueHitList.svelte', () => ({ default: () => {} }))
vi.mock('../lib/library.svelte', () => ({ library: { load: async () => {} } }))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  metaStatus: async () => ({ available: true }),
  dialogueStatus: async () => {
    if (index.status === 'pending') return new Promise(() => {})
    if (index.status === 'fails') throw new Error('hitomi is slow today')
    return {
      supported: true,
      recognition: index.recognition,
      counts: { pending: 0, done: index.done, failed: 0 },
    }
  },
  search: async (...args: unknown[]) => {
    return asked.search(...args) ?? { ids: [3, 1, 2], terms: [], total: 3, narrowed: false }
  },
  dialogueSearch: async (...args: unknown[]) => {
    return (
      asked.dialogue(...args) ?? {
        hits: [],
        total: 0,
        reachable: 0,
        counts: { pending: 0, done: index.done, failed: 0 },
        narrowed: false,
      }
    )
  },
  metaSearch: async (...args: unknown[]) => {
    asked.local(...args)
    return { ids: [], total: 0 }
  },
  phraseScenes: async (...args: unknown[]) => (await asked.meaning(...args)) ?? [],
}))

beforeEach(() => {
  index.done = 5
  index.recognition = true
  index.status = 'answers'
  stub.offering = true
  localStorage.clear()
  forget()
  // Reset, not cleared: a case that sets an answer and fails early must not
  // hand it to the next one.
  asked.search.mockReset()
  asked.dialogue.mockReset()
  asked.local.mockClear()
  asked.meaning.mockClear()
  // The reader has picked lowest number first; each case says whether it applies.
  remember({ language: 'all', kind: 'all', order: 'asc' })
})

const opened = (changes: Partial<SearchState>) =>
  render(Search, { params: { ...defaultSearch, order: 'asc', ...changes } })

const control = (screen: ReturnType<typeof opened>) =>
  screen.queryByRole('combobox', { name: t('search.order') })

/// The order argument of the last call: `api.search(params, order, signal)`.
const tagOrder = () => asked.search.mock.lastCall?.[1]
/// `api.dialogueSearch(q, offset, limit, order, signal)`.
const dialogueOrder = () => asked.dialogue.mock.lastCall?.[3]

describe('lowest number first', () => {
  test('is asked of the tag index, and offered, for a tag search', async () => {
    const screen = opened({ scope: 'hitomi', query: 'glasses' })
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    expect(tagOrder()).toBe('asc')
    expect(control(screen)).toHaveValue('asc')
  })

  test('is asked of the dialogue word for word', async () => {
    const screen = opened({ scope: 'dialogue', query: '좋아' })
    await waitFor(() => expect(asked.dialogue).toHaveBeenCalled())
    expect(dialogueOrder()).toBe('asc')
    expect(control(screen)).toBeInTheDocument()
  })

  test('reaches both previews of an everywhere search', async () => {
    const screen = opened({ scope: 'all', query: 'glasses' })
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    await waitFor(() => expect(asked.dialogue).toHaveBeenCalled())
    expect(tagOrder()).toBe('asc')
    expect(dialogueOrder()).toBe('asc')
    expect(control(screen)).toBeInTheDocument()
  })

  test.each<[string, Partial<SearchState>]>([
    ['browsing with an empty box', { scope: 'hitomi', query: '' }],
    ['a popularity sort', { scope: 'hitomi', query: 'glasses', sort: 'week' }],
    ['exclusions only', { scope: 'hitomi', query: '-yaoi' }],
  ])('is neither asked nor offered for %s', async (_name, changes) => {
    const screen = opened(changes)
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    expect(tagOrder()).toBe('default')
    expect(control(screen)).toBeNull()
  })

  test('is not offered for the local snapshot', async () => {
    const screen = opened({ scope: 'local', query: 'glasses' })
    await waitFor(() => expect(asked.local).toHaveBeenCalled())
    expect(asked.search).not.toHaveBeenCalled()
    expect(control(screen)).toBeNull()
  })

  test('is not offered for the dialogue with an empty box', async () => {
    const screen = opened({ scope: 'dialogue', query: '' })
    await waitFor(() => expect(screen.container.querySelector('.count')).toBeInTheDocument())
    expect(asked.dialogue).not.toHaveBeenCalled()
    expect(control(screen)).toBeNull()
  })

  test('is not offered for dialogue by meaning', async () => {
    const screen = opened({ scope: 'dialogue', mode: 'meaning', query: '좋아' })
    await waitFor(() => expect(screen.container.querySelector('.count')).toBeInTheDocument())
    expect(asked.dialogue).not.toHaveBeenCalled()
    expect(control(screen)).toBeNull()
  })
})

describe('the order control', () => {
  test('names the default as the source orders it', async () => {
    const screen = opened({ scope: 'hitomi', query: 'glasses', order: 'default' })
    await waitFor(() => expect(control(screen)).toBeInTheDocument())
    expect(screen.getByRole('option', { name: t('search.orderNewest') })).toBeInTheDocument()
    expect(screen.getByRole('option', { name: t('sort.idAsc') })).toBeInTheDocument()
    expect(tagOrder()).toBe('default')
  })

  test('changing it goes to an address that carries the choice, and remembers it', async () => {
    location.hash = '#/?q=glasses&scope=hitomi'
    const screen = opened({ scope: 'hitomi', query: 'glasses' })
    const select = await waitFor(() => {
      const found = control(screen)
      if (!found) throw new Error('no control yet')
      return found
    })
    await fireEvent.change(select, { target: { value: 'default' } })
    expect(location.hash).toBe('#/?q=glasses&scope=hitomi&order=default')
    expect(preferred.order).toBe('default')
  })

  test('names the dialogue\'s default as its best match', async () => {
    const screen = opened({ scope: 'dialogue', query: '좋아' })
    await waitFor(() => expect(control(screen)).toBeInTheDocument())
    expect(screen.getByRole('option', { name: t('search.orderBestMatch') })).toBeInTheDocument()
  })

  test('names the default of an everywhere search plainly, as it covers both', async () => {
    const screen = opened({ scope: 'all', query: 'glasses' })
    await waitFor(() => expect(control(screen)).toBeInTheDocument())
    expect(screen.getByRole('option', { name: t('search.orderUsual') })).toBeInTheDocument()
  })

  test('switching back to the default on the same search asks again', async () => {
    const screen = opened({ scope: 'hitomi', query: 'glasses' })
    await waitFor(() => expect(asked.search).toHaveBeenCalledTimes(1))
    expect(tagOrder()).toBe('asc')
    await screen.rerender({ params: { ...defaultSearch, scope: 'hitomi', query: 'glasses', order: 'default' } })
    await waitFor(() => expect(asked.search).toHaveBeenCalledTimes(2))
    expect(tagOrder()).toBe('default')
  })

  test('an address that says the default wins over a preference for lowest first', async () => {
    const route = parse('#/?q=glasses&scope=hitomi&order=default')
    if (route.name !== 'search') throw new Error('not a search')
    render(Search, { params: route })
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    expect(tagOrder()).toBe('default')
  })
})

describe('nothing found', () => {
  // hitomi having no list for a tag comes back as an ordinary empty page,
  // and the reader is told so rather than shown a failure. The failure was
  // in the default order, so this asks in it rather than in lowest first.
  test('an empty page reads as no results, not as an error', async () => {
    asked.search.mockReturnValueOnce({ ids: [], terms: [], total: 0, narrowed: false })
    const screen = opened({ scope: 'hitomi', query: 'female:zz_no_such_tag_qx', order: 'default' })
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    expect(tagOrder()).toBe('default')
    await waitFor(() =>
      expect(screen.getByRole('status')).toHaveTextContent(
        t('search.noResultsFor', { query: 'female:zz_no_such_tag_qx' }),
      ),
    )
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })
})

describe('one result', () => {
  test('is counted as one', async () => {
    asked.search.mockReturnValueOnce({ ids: [4], terms: [], total: 1, narrowed: false })
    const screen = opened({ scope: 'hitomi', query: 'glasses' })
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('1 result'))
    expect(screen.getByRole('status')).not.toHaveTextContent('1 results')
  })
})

const typo: api.Term = {
  input: 'female:glases',
  used: 'female:glases',
  alternatives: [],
  translated: false,
  excluded: false,
  meant: 'female:glasses',
}

describe('a tag one edit away from one that exists', () => {
  beforeEach(() => {
    location.hash = ''
  })

  test('is offered, and only searched when the reader follows it', async () => {
    asked.search.mockReturnValue({ ids: [], terms: [typo], total: 0, narrowed: false })
    const screen = opened({ scope: 'hitomi', query: 'glasses female:glases' })
    const offer = await screen.findByRole('link', { name: 'female:glasses' })
    expect(offer.closest('p')).toHaveTextContent(
      t('search.didYouMean', { word: 'female:glasses' }),
    )
    expect(asked.search).toHaveBeenCalledTimes(1)
    expect(asked.search.mock.lastCall?.[0].q).toBe('glasses female:glases')
    expect(location.hash).toBe('')

    const to = new URLSearchParams(offer.getAttribute('href')?.split('?')[1])
    expect(to.get('q')).toBe('glasses female:glasses')
    expect(to.get('scope')).toBe('hitomi')
  })

  test('swaps every term that carries it in one link', async () => {
    const other = { ...typo, input: 'female:glasse', used: 'female:glasse' }
    asked.search.mockReturnValue({ ids: [], terms: [typo, other], total: 0, narrowed: false })
    const screen = opened({ scope: 'hitomi', query: 'female:glases female:glasse' })
    const offer = await screen.findByRole('link', { name: 'female:glasses' })
    const to = new URLSearchParams(offer.getAttribute('href')?.split('?')[1])
    expect(to.get('q')).toBe('female:glasses female:glasses')
  })

  test('is offered by an everywhere search that found nothing', async () => {
    asked.search.mockReturnValue({ ids: [], terms: [typo], total: 0, narrowed: false })
    const screen = opened({ scope: 'all', query: 'female:glases' })
    expect(await screen.findByRole('link', { name: 'female:glasses' })).toBeInTheDocument()
  })

  test('is offered once however many terms it is offered for', async () => {
    asked.search.mockReturnValue({ ids: [], terms: [typo, typo], total: 0, narrowed: false })
    const screen = opened({ scope: 'hitomi', query: 'female:glases female:glases' })
    await screen.findByRole('link', { name: 'female:glasses' })
    expect(screen.getAllByRole('link', { name: 'female:glasses' })).toHaveLength(1)
  })

  test('is not offered over results', async () => {
    asked.search.mockReturnValue({ ids: [1], terms: [typo], total: 1, narrowed: false })
    const screen = opened({ scope: 'hitomi', query: 'female:glases' })
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('1 result'))
    expect(screen.queryByRole('link', { name: 'female:glasses' })).toBeNull()
  })
})

describe('a search that found nothing under a filter the reader did not set', () => {
  const nothing = { ids: [], terms: [], total: 0, narrowed: false }
  // The interface language chose it, as a first launch in Korean does.
  beforeEach(() => {
    pickedThisVisit.clear()
    preferred.language = 'korean'
  })

  const wayOut = (screen: ReturnType<typeof opened>) =>
    screen.queryByRole('link', { name: t('search.allLanguages') })

  test('offers the same search in every language', async () => {
    asked.search.mockReturnValue(nothing)
    const screen = opened({ scope: 'hitomi', query: 'glasses', language: 'korean' })
    await waitFor(() => expect(wayOut(screen)).toBeInTheDocument())
    // In the status line, so it is read out with the empty result.
    expect(screen.getByRole('status')).toHaveTextContent(
      `${t('search.noResultsFor', { query: 'glasses' })} ${t('search.onlyLanguage', { language: t('lang.korean') })}`,
    )
    const to = new URLSearchParams(wayOut(screen)?.getAttribute('href')?.split('?')[1])
    expect(to.get('q')).toBe('glasses')
    expect(to.get('language')).toBe('all')
    expect(to.get('scope')).toBe('hitomi')
  })

  test('names both when the type was not set either', async () => {
    preferred.kind = 'manga'
    asked.search.mockReturnValue(nothing)
    const screen = opened({ scope: 'hitomi', query: 'glasses', language: 'korean', kind: 'manga' })
    const link = await screen.findByRole('link', { name: t('search.allLanguagesKinds') })
    const to = new URLSearchParams(link.getAttribute('href')?.split('?')[1])
    expect(to.get('language')).toBe('all')
    expect(to.get('kind')).toBe('all')
  })

  test('offers it under an everywhere search too, and says it in a status', async () => {
    asked.search.mockReturnValue(nothing)
    const screen = opened({ scope: 'all', query: 'glasses', language: 'korean' })
    await waitFor(() => expect(wayOut(screen)).toBeInTheDocument())
    const line = `${t('search.noResultsFor', { query: 'glasses' })} ${t('search.onlyLanguage', { language: t('lang.korean') })}`
    expect(screen.getByRole('status').textContent?.trim()).toBe(line)
  })

  test('is not said by an everywhere search whose tag search failed', async () => {
    asked.search.mockImplementation(() => {
      throw new Error('hitomi is slow today')
    })
    const screen = opened({ scope: 'all', query: 'glasses', language: 'korean' })
    await waitFor(() =>
      expect(screen.getByRole('status').textContent?.trim()).toBe(
        t('search.noResultsFor', { query: 'glasses' }),
      ),
    )
    expect(wayOut(screen)).toBeNull()
  })

  test('is not offered for a filter the reader picked', async () => {
    remember({ language: 'korean' })
    asked.search.mockReturnValue(nothing)
    const screen = opened({ scope: 'hitomi', query: 'glasses', language: 'korean' })
    await waitFor(() =>
      expect(screen.getByRole('status')).toHaveTextContent(
        t('search.noResultsFor', { query: 'glasses' }),
      ),
    )
    expect(wayOut(screen)).toBeNull()
  })

  test('is not offered for a filter the address names', async () => {
    asked.search.mockReturnValue(nothing)
    const screen = opened({ scope: 'hitomi', query: 'glasses', language: 'japanese' })
    await waitFor(() =>
      expect(screen.getByRole('status')).toHaveTextContent(
        t('search.noResultsFor', { query: 'glasses' }),
      ),
    )
    expect(screen.queryByRole('link', { name: t('search.allLanguages') })).toBeNull()
  })

  test('is not offered over results', async () => {
    const screen = opened({ scope: 'hitomi', query: 'glasses', language: 'korean' })
    await waitFor(() =>
      expect(screen.getByRole('status')).toHaveTextContent(t('search.results', { n: number(3) })),
    )
    expect(wayOut(screen)).toBeNull()
  })
})

const offers = (screen: ReturnType<typeof opened>) =>
  screen.queryAllByTestId('corpus-offer').map((offer) => offer.dataset.ask)

describe('the corpus offer', () => {
  test('is not on the first screen before anything was looked for', async () => {
    const screen = opened({ scope: 'hitomi', query: '' })
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    expect(offers(screen)).toEqual([])
  })

  test('is asked once a first search has found something', async () => {
    const screen = opened({ scope: 'hitomi', query: 'glasses' })
    await waitFor(() => expect(offers(screen)).toEqual(['true']))
  })

  test('is not asked over a search that found nothing', async () => {
    asked.search.mockReturnValueOnce({ ids: [], terms: [], total: 0, narrowed: false })
    const screen = opened({ scope: 'hitomi', query: 'glasses', order: 'default' })
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent(t('search.noResultsFor', { query: 'glasses' })))
    expect(offers(screen)).toEqual([])
  })

  test('stays one panel across searches once asked', async () => {
    const screen = opened({ scope: 'hitomi', query: 'glasses' })
    await waitFor(() => expect(offers(screen)).toEqual(['true']))
    const before = built.count
    await screen.rerender({ params: { ...defaultSearch, order: 'asc', scope: 'hitomi', query: 'ponytail' } })
    expect(offers(screen)).toEqual(['true'])
    await waitFor(() => expect(asked.search).toHaveBeenCalledTimes(2))
    expect(offers(screen)).toEqual(['true'])
    expect(built.count).toBe(before)
  })

  test('is asked once an everywhere search has found something', async () => {
    const screen = opened({ scope: 'all', query: 'glasses' })
    await waitFor(() => expect(offers(screen)).toEqual(['true']))
  })

  test('stands beside dialogue results without asking', async () => {
    const screen = opened({ scope: 'dialogue', query: '좋아' })
    await waitFor(() => expect(asked.dialogue).toHaveBeenCalled())
    expect(offers(screen)).toEqual(['false'])
  })
})

describe('the dialogue with nothing in it', () => {
  test('explains what it searches and carries the corpus button, instead of an empty result', async () => {
    index.done = 0
    const screen = opened({ scope: 'dialogue', query: '좋아' })
    expect(await screen.findByRole('heading', { name: t('search.dialogueEmptyTitle') })).toBeInTheDocument()
    expect(screen.getByText(t('search.dialogueEmpty'))).toBeInTheDocument()
    expect(offers(screen)).toEqual(['false'])
    expect(screen.getByRole('status')).not.toHaveTextContent(t('search.noResultsFor', { query: '좋아' }))
    expect(control(screen)).toBeNull()
  })

  test('keeps one offer while it learns the index is empty', async () => {
    index.done = 0
    const before = built.count
    const screen = opened({ scope: 'dialogue', query: '좋아' })
    await screen.findByRole('heading', { name: t('search.dialogueEmptyTitle') })
    expect(offers(screen)).toEqual(['false'])
    expect(built.count - before).toBe(1)
  })

  test('is read out', async () => {
    index.done = 0
    const screen = opened({ scope: 'dialogue', query: '좋아' })
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent(t('search.dialogueEmptyTitle')))
  })

  test.each(['pending', 'fails'] as const)(
    'does not hold a dialogue search back while the status %s',
    async (status) => {
      index.status = status
      index.done = 0
      const screen = opened({ scope: 'dialogue', query: '좋아' })
      await waitFor(() => expect(asked.dialogue).toHaveBeenCalled())
      // The search's own answer says the index is empty.
      expect(await screen.findByRole('heading', { name: t('search.dialogueEmptyTitle') })).toBeInTheDocument()
    },
  )

  test('a search that finds the index filled is believed over an older status', async () => {
    index.done = 0
    const screen = opened({ scope: 'dialogue', query: '' })
    await screen.findByRole('heading', { name: t('search.dialogueEmptyTitle') })
    index.done = 5
    await screen.rerender({ params: { ...defaultSearch, order: 'asc', scope: 'dialogue', query: '좋아' } })
    await waitFor(() => expect(asked.dialogue).toHaveBeenCalled())
    await waitFor(() =>
      expect(screen.queryByRole('heading', { name: t('search.dialogueEmptyTitle') })).toBeNull(),
    )
  })

  test('asks again when the offer says dialogue came in', async () => {
    index.done = 0
    const screen = opened({ scope: 'dialogue', query: '' })
    await screen.findByRole('heading', { name: t('search.dialogueEmptyTitle') })
    index.done = 110000
    await fireEvent.click(screen.getByRole('button', { name: 'stub: corpus ready' }))
    await waitFor(() =>
      expect(screen.queryByRole('heading', { name: t('search.dialogueEmptyTitle') })).toBeNull(),
    )
  })

  test('searches a line already on screen again once dialogue comes in', async () => {
    index.done = 0
    const screen = opened({ scope: 'dialogue', query: '좋아' })
    await screen.findByRole('heading', { name: t('search.dialogueEmptyTitle') })
    expect(asked.dialogue).toHaveBeenCalledTimes(1)
    index.done = 40
    await fireEvent.click(screen.getByRole('button', { name: 'stub: corpus ready' }))
    await waitFor(() => expect(asked.dialogue).toHaveBeenCalledTimes(2))
    expect(asked.dialogue.mock.lastCall?.[0]).toBe('좋아')
  })

  test('searches the line again each time more dialogue has come in, so the count is the last search\'s', async () => {
    const coveredBy: number[] = []
    asked.dialogue.mockImplementation(() => {
      coveredBy.push(index.done)
    })
    index.done = 0
    const screen = opened({ scope: 'dialogue', query: '좋아' })
    await screen.findByRole('heading', { name: t('search.dialogueEmptyTitle') })
    // The offer says so twice: once the first works are in, and once the fetch ends.
    index.done = 1400
    await fireEvent.click(screen.getByRole('button', { name: 'stub: corpus ready' }))
    await waitFor(() => expect(coveredBy).toEqual([0, 1400]))
    index.done = 110000
    await fireEvent.click(screen.getByRole('button', { name: 'stub: corpus ready' }))
    await waitFor(() => expect(coveredBy).toEqual([0, 1400, 110000]))
    await waitFor(() =>
      expect(screen.getByRole('status')).toHaveTextContent(t('search.readSoFar', { n: number(110000) })),
    )
  })

  test('leaves a line that found something alone when more dialogue comes in', async () => {
    asked.dialogue.mockImplementation(() => ({
      hits: [{ gallery_id: 7, page: 3, score: 1, exact: true, snippet: ['좋아'] }],
      total: 1,
      reachable: 1,
      counts: { pending: 0, done: index.done, failed: 0 },
      narrowed: false,
    }))
    index.done = 1400
    const screen = opened({ scope: 'dialogue', query: '좋아' })
    await waitFor(() => expect(asked.dialogue).toHaveBeenCalledTimes(1))
    await waitFor(() =>
      expect(screen.getByRole('status')).toHaveTextContent('1 result'),
    )
    index.done = 110000
    await fireEvent.click(screen.getByRole('button', { name: 'stub: corpus ready' }))
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(asked.dialogue).toHaveBeenCalledTimes(1)
  })

  test('does not ask a meaning search again when more dialogue comes in', async () => {
    index.done = 0
    const screen = opened({ scope: 'dialogue', mode: 'meaning', query: '좋아' })
    await waitFor(() => expect(asked.meaning).toHaveBeenCalledTimes(1))
    index.done = 110000
    await fireEvent.click(screen.getByRole('button', { name: 'stub: corpus ready' }))
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(asked.meaning).toHaveBeenCalledTimes(1)
  })

  test('does not search a line again when the status only confirms what was there', async () => {
    const screen = opened({ scope: 'dialogue', query: '좋아' })
    await waitFor(() => expect(asked.dialogue).toHaveBeenCalledTimes(1))
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent(t('search.noResultsFor', { query: '좋아' })))
    await fireEvent.click(screen.getByRole('button', { name: 'stub: corpus ready' }))
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(asked.dialogue).toHaveBeenCalledTimes(1)
  })

  test('asks again on turning to the dialogue', async () => {
    index.done = 0
    const screen = opened({ scope: 'hitomi', query: 'glasses' })
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    index.done = 110000
    await screen.rerender({ params: { ...defaultSearch, order: 'asc', scope: 'dialogue', query: '' } })
    await waitFor(() => expect(screen.getByRole('status')).toBeInTheDocument())
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(screen.queryByRole('heading', { name: t('search.dialogueEmptyTitle') })).toBeNull()
  })

  test('says so with an empty box too', async () => {
    index.done = 0
    const screen = opened({ scope: 'dialogue', query: '' })
    expect(await screen.findByRole('heading', { name: t('search.dialogueEmptyTitle') })).toBeInTheDocument()
  })

  test('says the corpus is the way in where pages are not read', async () => {
    index.done = 0
    index.recognition = false
    const screen = opened({ scope: 'dialogue', query: '' })
    expect(await screen.findByText(t('dialogue.unsupportedPlain'))).toBeInTheDocument()
  })

  test('does not point at a corpus offer that is not there', async () => {
    index.done = 0
    index.recognition = false
    stub.offering = false
    const screen = opened({ scope: 'dialogue', query: '' })
    expect(await screen.findByText(t('search.dialogueNoCorpus'))).toBeInTheDocument()
    expect(screen.queryByText(t('dialogue.unsupportedPlain'))).toBeNull()
  })
})

// A phrase never reaches hitomi: it goes to an embedding server. A failure
// there is that server's to fix, whether or not the server named it.
describe('a meaning search that fails', () => {
  test('names a saved server that answered without a vector', async () => {
    asked.meaning.mockRejectedValueOnce(
      new ApiError('network', 'answered but gave no vector', 'saved_embedder_refused'),
    )
    const screen = opened({ scope: 'dialogue', mode: 'meaning', query: '좋아' })
    expect(await screen.findByText(t('error.code.saved_embedder_refused'))).toBeInTheDocument()
    expect(screen.queryByText(t('error.network'))).toBeNull()
  })

  test('does not blame hitomi for a failure nobody named', async () => {
    asked.meaning.mockRejectedValueOnce(new ApiError('network', 'connection reset'))
    const screen = opened({ scope: 'dialogue', mode: 'meaning', query: '좋아' })
    expect(await screen.findByText(t('error.embedderNetwork'))).toBeInTheDocument()
    expect(screen.queryByText(t('error.network'))).toBeNull()
  })
})

describe('the first run', () => {
  /// The real search bar opens its suggestions on focus; a stand-in box is
  /// enough to tell whether focus went there.
  function searchBox() {
    const box = document.createElement('search')
    box.innerHTML = '<input aria-label="search box">'
    document.body.append(box)
    return box.querySelector('input') as HTMLInputElement
  }

  afterEach(() => {
    document.querySelectorAll('search').forEach((box) => box.remove())
    byTouch.is = false
  })

  test('a chip moves focus to the results, not into the search box', async () => {
    const input = searchBox()
    const screen = opened({ scope: 'hitomi', query: '' })
    await fireEvent.click(screen.getByRole('button', { name: 'stub: first-run chip' }))
    const main = screen.container.querySelector('main')
    await waitFor(() => expect(document.activeElement).toBe(main))
    expect(input).not.toHaveFocus()
  })

  test('closing it puts focus in the search box where there is a keyboard', async () => {
    const input = searchBox()
    const screen = opened({ scope: 'hitomi', query: '' })
    await fireEvent.click(screen.getByRole('button', { name: 'stub: first-run close' }))
    await waitFor(() => expect(input).toHaveFocus())
  })

  test('closing it on a touch screen does not raise the keyboard', async () => {
    byTouch.is = true
    const input = searchBox()
    const screen = opened({ scope: 'hitomi', query: '' })
    await fireEvent.click(screen.getByRole('button', { name: 'stub: first-run close' }))
    const main = screen.container.querySelector('main')
    await waitFor(() => expect(document.activeElement).toBe(main))
    expect(input).not.toHaveFocus()
  })

  test('ends with a first search', async () => {
    opened({ scope: 'hitomi', query: 'glasses' })
    await waitFor(() => expect(localStorage.getItem(FIRST_RUN_OVER)).toBe('yes'))
  })

  test('goes on while nothing was looked for', async () => {
    opened({ scope: 'hitomi', query: '' })
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    expect(localStorage.getItem(FIRST_RUN_OVER)).toBeNull()
  })
})

// What the reader typed is theirs, not the interface's: marked with the
// `lang` of its script, a Hangul query under the Japanese interface keeps
// whole words instead of breaking between syllables. Placeholder text only.
describe.each(['en', 'ko', 'ja'] as const)('a query said back under the %s interface', (locale) => {
  const KOREAN = '아주긴한국어검색어자리표시자'
  const nothing = { ids: [], terms: [], total: 0, narrowed: false }
  beforeEach(() => i18n.set(locale))
  afterEach(() => i18n.set('en'))

  const typedIn = (status: HTMLElement) => status.querySelector('.content-lang')

  test.each(['hitomi', 'all'] as const)('in the %s empty line', async (scope) => {
    asked.search.mockReturnValue(nothing)
    const screen = opened({ scope, query: KOREAN, order: 'default' })
    await waitFor(() =>
      expect(screen.getByRole('status')).toHaveTextContent(t('search.noResultsFor', { query: KOREAN })),
    )
    const status = screen.getByRole('status')
    expect(status.textContent?.trim()).toBe(t('search.noResultsFor', { query: KOREAN }))
    expect(typedIn(status)?.textContent).toBe(KOREAN)
    expect(typedIn(status)?.getAttribute('lang')).toBe('ko')
  })

  test('in the dialogue empty line, before what has been read', async () => {
    const screen = opened({ scope: 'dialogue', query: KOREAN, order: 'default' })
    const line = [
      t('search.noResultsFor', { query: KOREAN }),
      t('search.readSoFar', { n: number(index.done) }),
    ].join(' · ')
    await waitFor(() => expect(screen.getByRole('status').textContent?.trim()).toBe(line))
    expect(typedIn(screen.getByRole('status'))?.getAttribute('lang')).toBe('ko')
  })

  test('with no tag for a Latin query', async () => {
    asked.search.mockReturnValue(nothing)
    const screen = opened({ scope: 'hitomi', query: 'glasses', order: 'default' })
    await waitFor(() =>
      expect(screen.getByRole('status').textContent?.trim()).toBe(
        t('search.noResultsFor', { query: 'glasses' }),
      ),
    )
    expect(typedIn(screen.getByRole('status'))?.hasAttribute('lang')).toBe(false)
  })
})

describe('a search reloaded after its kept results are gone', () => {
  const page = (params: api.SearchParams) => ({
    ids: Array.from({ length: params.limit }, (_, at) => 777000001 + params.offset + at),
    terms: [],
    total: 500,
    narrowed: false,
  })

  afterEach(() => history.replaceState(null, ''))

  test('asks for as many results as its history entry says were loaded', async () => {
    history.replaceState(
      { tsuburuPlace: { count: 75, at: { href: '#/g/777000060', nth: 0, top: 80 }, opened: true } },
      '',
    )
    asked.search.mockImplementation(page)
    opened({ scope: 'hitomi', query: 'glasses', order: 'default' })
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    expect(asked.search.mock.calls.map(([params]) => [params.offset, params.limit])).toEqual([[0, 75]])
  })

  test('in answers the server can give, for more than a hundred', async () => {
    history.replaceState({ tsuburuPlace: { count: 150 } }, '')
    asked.search.mockImplementation(page)
    opened({ scope: 'hitomi', query: 'glasses', order: 'default' })
    await waitFor(() => expect(asked.search).toHaveBeenCalledTimes(2))
    expect(asked.search.mock.calls.map(([params]) => [params.offset, params.limit])).toEqual([
      [0, 100],
      [100, 50],
    ])
  })

  test('a new search asks for its first page only', async () => {
    asked.search.mockImplementation(page)
    opened({ scope: 'hitomi', query: 'glasses', order: 'default' })
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    expect(asked.search.mock.calls.map(([params]) => [params.offset, params.limit])).toEqual([[0, 25]])
  })

  test('a dialogue search asks for as many lines as were loaded', async () => {
    history.replaceState({ tsuburuPlace: { count: 75 } }, '')
    asked.dialogue.mockImplementation((_q: string, offset: number, limit: number) => ({
      hits: Array.from({ length: limit }, (_, at) => ({
        gallery_id: 777000001 + offset + at,
        page: 0,
        snippet: ['placeholder'],
        exact: true,
        score: 1,
      })),
      total: 500,
      reachable: 500,
      counts: { pending: 0, done: index.done, failed: 0 },
      narrowed: false,
    }))
    opened({ scope: 'dialogue', mode: 'words', query: 'placeholder' })
    await waitFor(() => expect(asked.dialogue).toHaveBeenCalled())
    expect(asked.dialogue.mock.calls.map(([, offset, limit]) => [offset, limit])).toEqual([[0, 75]])
  })

  test('cut short by a failure, keeps what came, and Retry asks for the rest', async () => {
    history.replaceState({ tsuburuPlace: { count: 150 } }, '')
    let down = true
    asked.search.mockImplementation((params: api.SearchParams) => {
      if (down && params.offset >= 100) throw new Error('offline')
      return page(params)
    })
    const screen = opened({ scope: 'hitomi', query: 'glasses', order: 'default' })
    const retry = await screen.findByRole('button', { name: t('common.retry') })
    // The count stays what was loaded, for the retry to fill to.
    expect(history.state.tsuburuPlace.count).toBe(150)
    down = false
    asked.search.mockClear()
    await fireEvent.click(retry)
    await waitFor(() => expect(asked.search).toHaveBeenCalled())
    expect(asked.search.mock.calls.map(([params]) => [params.offset, params.limit])).toEqual([[100, 50]])
  })
})

describe('the search across every source', () => {
  test('asks hitomi once, though the statuses that add its other sections answer after it', async () => {
    opened({ scope: 'all', query: 'glasses' })
    await waitFor(() => expect(asked.dialogue).toHaveBeenCalled())
    await waitFor(() => expect(asked.local).toHaveBeenCalled())
    expect(asked.search).toHaveBeenCalledTimes(1)
  })
})
