/// A kind of work the interface has no name for is shown as hitomi wrote it,
/// wherever a kind is shown.

import { describe, expect, test, vi } from 'vitest'
import { render } from '@testing-library/svelte'
import { tick } from 'svelte'
import SearchBar from './SearchBar.svelte'
import DialogueHitList from './DialogueHitList.svelte'
import { defaultSearch } from './router'
import type { Card } from './api'

vi.mock('./cards.svelte', () => ({
  peek: () => null,
  card: async (id: number): Promise<Card> => ({
    id,
    title: 'A work',
    kind: 'anthology',
    language: null,
    pages: 3,
    artists: [],
    groups: [],
    tags: [],
    thumbnail: null,
  }),
}))

describe('a kind without a name', () => {
  test('the search filters summary names it as written', () => {
    vi.stubGlobal('matchMedia', () => ({
      matches: false,
      addEventListener: () => {},
      removeEventListener: () => {},
    }))
    const screen = render(SearchBar, {
      params: { ...defaultSearch, kind: 'anthology' },
      onchange: () => {},
    })

    const summary = screen.container.querySelector('summary')
    expect(summary).toHaveTextContent('anthology')
    expect(summary).not.toHaveTextContent('undefined')
  })

  test('a dialogue hit names it as written', async () => {
    const screen = render(DialogueHitList, {
      hits: [{ gallery_id: 7, page: 1, score: 1, exact: true, snippet: ['line'] }],
    })
    await vi.waitFor(() => expect(screen.container.querySelector('.meta')).not.toBeNull())
    await tick()

    const meta = screen.container.querySelector('.meta')
    expect(meta).toHaveTextContent('anthology')
    expect(meta).not.toHaveTextContent('undefined')
  })
})
