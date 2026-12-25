/// The fact lines joined by ` · ` carry `whole-words`, so under Japanese they
/// break only at the spaces around the dots (not 24ペー / ジ). They live in
/// components that wholeWords.test.ts mocks out, so they are checked here.

import { tick } from 'svelte'
import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, render } from '@testing-library/svelte'
import Card from './Card.svelte'
import DialogueHitList from './DialogueHitList.svelte'

vi.mock('./library.svelte', () => ({
  library: { has: () => false, unavailable: false, load: async () => {}, toggle: async () => {} },
  read: { of: () => null, load: async () => {} },
  downloaded: { of: () => null, load: async () => {} },
}))
vi.mock('./cards.svelte', () => ({
  peek: () => null,
  card: async (id: number) => ({
    id,
    title: 'placeholder',
    kind: null,
    language: null,
    pages: 24,
    artists: ['placeholder'],
    groups: [],
    tags: [],
    thumbnail: null,
  }),
  forget: () => {},
}))

afterEach(cleanup)

async function settle() {
  for (let i = 0; i < 5; i++) {
    await Promise.resolve()
    await tick()
  }
}

test('a card fact line', () => {
  const screen = render(Card, {
    id: 1,
    preset: {
      id: 1,
      title: 'placeholder',
      language: null,
      kind: null,
      pages: 24,
      thumbnail_hash: 'placeholder',
    },
    progress: { page: 0, pages: 24 },
  })
  const meta = screen.container.querySelector('.meta')!
  expect(meta.textContent).toContain('#1')
  expect(meta.classList.contains('whole-words')).toBe(true)
})

test('a dialogue hit fact line', async () => {
  const screen = render(DialogueHitList, {
    hits: [{ gallery_id: 1, page: 0, score: 1, exact: true, snippet: ['placeholder'] }],
  })
  await settle()
  const meta = screen.container.querySelector('.meta')!
  expect(meta.textContent).toContain('placeholder')
  expect(meta.classList.contains('whole-words')).toBe(true)
})
