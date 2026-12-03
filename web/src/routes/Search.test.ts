/// The order a search is asked in, and where the reader can change it.

import { beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render, waitFor } from '@testing-library/svelte'
import { t } from '../lib/i18n.svelte'
import { preferred, remember } from '../lib/preferences'
import { forget } from '../lib/results.svelte'
import { defaultSearch, type SearchState } from '../lib/router'
import Search from './Search.svelte'

const asked = vi.hoisted(() => ({ search: vi.fn(), dialogue: vi.fn(), local: vi.fn() }))

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/SearchBar.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', () => ({ default: () => {} }))
vi.mock('../lib/CorpusOffer.svelte', () => ({ default: () => {} }))
vi.mock('../lib/DialogueHitList.svelte', () => ({ default: () => {} }))
vi.mock('../lib/library.svelte', () => ({ library: { load: async () => {} } }))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  metaStatus: async () => ({ available: true }),
  dialogueStatus: async () => ({ supported: true, counts: { pending: 0, done: 5, failed: 0 } }),
  search: async (...args: unknown[]) => {
    asked.search(...args)
    return { ids: [3, 1, 2], terms: [], total: 3, narrowed: false }
  },
  dialogueSearch: async (...args: unknown[]) => {
    asked.dialogue(...args)
    return { hits: [], total: 0, reachable: 0, counts: { pending: 0, done: 5, failed: 0 }, narrowed: false }
  },
  metaSearch: async (...args: unknown[]) => {
    asked.local(...args)
    return { ids: [], total: 0 }
  },
  phraseScenes: async () => [],
}))

beforeEach(() => {
  forget()
  asked.search.mockClear()
  asked.dialogue.mockClear()
  asked.local.mockClear()
  // The reader has picked lowest number first; each case says whether it applies.
  remember({ language: 'all', kind: 'all', order: 'asc' })
})

const opened = (changes: Partial<SearchState>) =>
  render(Search, { params: { ...defaultSearch, order: 'asc', ...changes } })

const control = (screen: ReturnType<typeof opened>) =>
  screen.queryByRole('combobox', { name: t('sort.by') })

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
})
