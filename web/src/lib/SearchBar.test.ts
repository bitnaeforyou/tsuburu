/// Where the search bar lets a reader look: dialogue search is there to be
/// found before anything has been read.

import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { render } from '@testing-library/svelte'
import { t } from './i18n.svelte'
import { defaultSearch } from './router'
import SearchBar from './SearchBar.svelte'

vi.mock('./ViewToggle.svelte', () => ({ default: () => {} }))
vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  words: async () => [],
}))

beforeEach(() => {
  vi.stubGlobal('matchMedia', () => ({
    matches: true,
    addEventListener: () => {},
    removeEventListener: () => {},
  }))
})

afterEach(() => {
  vi.unstubAllGlobals()
})

const bar = (dialogueSupported: boolean) =>
  render(SearchBar, { params: defaultSearch, onchange: () => {}, dialogueSupported })

test('offers the dialogue wherever it can be searched, with nothing in it yet', () => {
  const screen = bar(true)
  expect(screen.getByRole('combobox', { name: t('search.in') })).toBeInTheDocument()
  expect(screen.getByRole('option', { name: t('search.scopeDialogue') })).toBeInTheDocument()
})

test('does not offer it where it cannot be searched', () => {
  const screen = bar(false)
  expect(screen.queryByRole('option', { name: t('search.scopeDialogue') })).toBeNull()
})
