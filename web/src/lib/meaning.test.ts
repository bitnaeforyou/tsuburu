/// Meaning search while it is not offered: nothing reaches it, and a model a
/// reader had switched on is switched off without losing its weights.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { render } from '@testing-library/svelte'
import { t } from './i18n.svelte'
import { defaultSearch, parse } from './router'
import { meaningSearchOffered, stopHiddenModel } from './meaning'
import SearchBar from './SearchBar.svelte'

const model = vi.hoisted(() => ({ state: 'off', disable: vi.fn() }))

vi.mock('./ViewToggle.svelte', () => ({ default: () => {} }))
vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  modelState: async () => ({ state: model.state, kept: true, bytes: 1, supported: true }),
  disableModel: async () => {
    model.disable()
    return { state: 'off', kept: true, bytes: 1, supported: true }
  },
  words: async () => [],
}))

afterEach(() => {
  vi.unstubAllGlobals()
})

beforeEach(() => {
  model.state = 'off'
  model.disable.mockClear()
})

test('is not offered', () => {
  expect(meaningSearchOffered).toBe(false)
})

describe('an address that asks for meaning', () => {
  test('is read as word for word', () => {
    const route = parse('#/?q=hello&scope=dialogue&mode=meaning')
    expect(route).toMatchObject({ name: 'search', scope: 'dialogue', mode: 'words' })
  })
})

describe('the search bar', () => {
  test('offers no way to match by meaning in the dialogue', () => {
    vi.stubGlobal('matchMedia', () => ({
      matches: true,
      addEventListener: () => {},
      removeEventListener: () => {},
    }))
    const screen = render(SearchBar, {
      params: { ...defaultSearch, scope: 'dialogue' },
      onchange: () => {},
      dialogueSupported: true,
    })
    expect(screen.getByRole('combobox', { name: t('search.in') })).toHaveValue('dialogue')
    expect(screen.queryByText(t('dialogue.mode'))).toBeNull()
    expect(screen.queryByText(t('dialogue.modeMeaning'))).toBeNull()
  })
})

describe('a model switched on before it was hidden', () => {
  test.each(['ready', 'fetching', 'starting', 'failed'])('is switched off when %s', async (state) => {
    model.state = state
    await stopHiddenModel()
    expect(model.disable).toHaveBeenCalledTimes(1)
  })

  test('is left alone when already off', async () => {
    await stopHiddenModel()
    expect(model.disable).not.toHaveBeenCalled()
  })
})
