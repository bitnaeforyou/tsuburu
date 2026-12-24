/// Clearing the reading history asks first, in place of the button that
/// asked. Focus goes with the question and comes back with the answer, so a
/// keyboard or screen-reader user is never left on a button that vanished.

import { tick } from 'svelte'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render } from '@testing-library/svelte'
import { t } from '../lib/i18n.svelte'
import History from './History.svelte'

const clearing = vi.hoisted(() => ({ fails: false }))

vi.mock('../lib/LocalePicker.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', () => ({ default: () => {} }))
vi.mock('../lib/library.svelte', () => ({
  library: { load: async () => {} },
  read: { forget: () => {} },
}))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  updateState: () => new Promise(() => {}),
  history: async () => ({
    items: [
      {
        id: 1,
        title: 'placeholder',
        language: null,
        kind: null,
        pages: 1,
        thumbnail_hash: null,
        last_seen_at: 0,
        last_page: 0,
      },
    ],
  }),
  clearHistory: async () => {
    if (clearing.fails) throw new Error('placeholder failure')
  },
}))

beforeEach(() => {
  clearing.fails = false
  vi.stubGlobal('scrollTo', vi.fn())
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

async function settle() {
  for (let i = 0; i < 5; i++) {
    await Promise.resolve()
    await tick()
  }
}

async function asked() {
  const screen = render(History)
  await settle()
  await fireEvent.click(screen.getByRole('button', { name: t('history.clear') }))
  await settle()
  return screen
}

describe('the clear confirm', () => {
  test('takes focus to its safe answer when it opens', async () => {
    const screen = await asked()
    expect(document.activeElement).toBe(screen.getByRole('button', { name: t('common.cancel') }))
  })

  test('gives focus back to the clear button when cancelled', async () => {
    const screen = await asked()
    await fireEvent.click(screen.getByRole('button', { name: t('common.cancel') }))
    await settle()
    expect(document.activeElement).toBe(screen.getByRole('button', { name: t('history.clear') }))
  })

  test('gives focus back to the clear button when clearing failed', async () => {
    clearing.fails = true
    const screen = await asked()
    await fireEvent.click(screen.getByRole('button', { name: t('history.confirmYes') }))
    await settle()
    expect(document.activeElement).toBe(screen.getByRole('button', { name: t('history.clear') }))
  })

  test('takes focus to the page once the history and its button are gone', async () => {
    const screen = await asked()
    await fireEvent.click(screen.getByRole('button', { name: t('history.confirmYes') }))
    await settle()
    expect(screen.queryByRole('button', { name: t('history.clear') })).toBeNull()
    expect(document.activeElement).toBe(screen.container.querySelector('main'))
  })
})
