/// Where the search bar lets a reader look: dialogue search is there to be
/// found before anything has been read.

import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { fireEvent, render } from '@testing-library/svelte'
import { i18n, t } from './i18n.svelte'
import { defaultSearch } from './router'
import SearchBar from './SearchBar.svelte'

vi.mock('./ViewToggle.svelte', () => ({ default: () => {} }))
const offered = vi.hoisted(() => ({ words: [] as { used: string; shown: string; works?: number }[] }))

vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  words: async () => offered.words,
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
  offered.words = []
  i18n.set('en')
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

test('says the namespace of a suggestion in the interface language and searches hitomi\'s', async () => {
  i18n.set('ko')
  offered.words = [{ used: 'female:glasses', shown: 'female:안경', works: 5 }]
  const onchange = vi.fn()
  const screen = render(SearchBar, { params: defaultSearch, onchange, dialogueSupported: false })
  const box = screen.getByRole('combobox', { name: t('nav.search') })
  await fireEvent.focus(box)
  await fireEvent.input(box, { target: { value: 'gla' } })

  const option = await screen.findByRole('option', { name: /여성:안경/ })
  expect(option).not.toHaveTextContent('female:안경')
  await fireEvent.click(option)
  expect(onchange).toHaveBeenLastCalledWith({ query: 'female:glasses' })
})

test('shows what is searched beside a suggestion whose prefix alone was translated', async () => {
  i18n.set('ja')
  offered.words = [{ used: 'female:glasses', shown: 'female:glasses', works: 5 }]
  const screen = render(SearchBar, { params: defaultSearch, onchange: vi.fn(), dialogueSupported: false })
  const box = screen.getByRole('combobox', { name: t('nav.search') })
  await fireEvent.focus(box)
  await fireEvent.input(box, { target: { value: 'gla' } })

  const option = await screen.findByRole('option', { name: /女性:glasses/ })
  expect(option).toHaveTextContent('female:glasses')
})
