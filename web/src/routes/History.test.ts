/// Clearing the reading history asks first, in place of the button that
/// asked. Focus goes with the question and comes back with the answer, so a
/// keyboard or screen-reader user is never left on a button that vanished.

import { tick } from 'svelte'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render } from '@testing-library/svelte'
import { t } from '../lib/i18n.svelte'
import History from './History.svelte'

const clearing = vi.hoisted(() => ({ fails: false, held: null as Promise<void> | null, calls: 0 }))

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
    clearing.calls += 1
    if (clearing.held) await clearing.held
    if (clearing.fails) throw new Error('placeholder failure')
  },
}))

beforeEach(() => {
  clearing.fails = false
  clearing.held = null
  clearing.calls = 0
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

  test('gives focus back to the clear button on Escape', async () => {
    const screen = await asked()
    await fireEvent.keyDown(document.activeElement!, { key: 'Escape' })
    await settle()
    expect(screen.queryByRole('button', { name: t('common.cancel') })).toBeNull()
    expect(document.activeElement).toBe(screen.getByRole('button', { name: t('history.clear') }))
  })

  test('stays open on an Escape pressed outside it', async () => {
    const screen = await asked()
    const elsewhere = document.createElement('input')
    document.body.append(elsewhere)
    elsewhere.focus()
    await fireEvent.keyDown(elsewhere, { key: 'Escape' })
    await settle()
    expect(screen.getByRole('group', { name: t('history.confirm') })).toBeInTheDocument()
    expect(document.activeElement).toBe(elsewhere)
    elsewhere.remove()
  })

  test('ignores Escape once the clear has been answered', async () => {
    let answer: () => void = () => {}
    clearing.held = new Promise<void>((resolve) => (answer = resolve))
    const screen = await asked()
    await fireEvent.click(screen.getByRole('button', { name: t('history.confirmYes') }))
    await fireEvent.keyDown(document.activeElement!, { key: 'Escape' })
    await settle()
    expect(screen.getByRole('group', { name: t('history.confirm') })).toBeInTheDocument()
    answer()
    await settle()
    expect(screen.queryByRole('button', { name: t('history.clear') })).toBeNull()
    expect(document.activeElement).toBe(screen.container.querySelector('main'))
  })

  test('sends one clear however often it is pressed, and Cancel waits for it', async () => {
    let answer: () => void = () => {}
    clearing.held = new Promise<void>((resolve) => (answer = resolve))
    const screen = await asked()
    const yes = screen.getByRole('button', { name: t('history.confirmYes') })
    const cancel = screen.getByRole('button', { name: t('common.cancel') })
    yes.focus()
    await fireEvent.click(yes)
    await settle()
    expect(yes).toHaveAttribute('aria-disabled', 'true')
    expect(cancel).toHaveAttribute('aria-disabled', 'true')
    await fireEvent.click(yes)
    await fireEvent.click(cancel)
    await settle()
    expect(clearing.calls).toBe(1)
    expect(screen.getByRole('group', { name: t('history.confirm') })).toBeInTheDocument()
    expect(document.activeElement).toBe(yes)
    answer()
    await settle()
    expect(clearing.calls).toBe(1)
    expect(document.activeElement).toBe(screen.container.querySelector('main'))
  })

  test('is named by its question', async () => {
    const screen = await asked()
    const group = screen.getByRole('group', { name: t('history.confirm') })
    expect(group).toContainElement(screen.getByRole('button', { name: t('common.cancel') }))
    expect(group).toContainElement(screen.getByRole('button', { name: t('history.confirmYes') }))
  })

  test('leaves focus alone when the clear answers after the screen is gone', async () => {
    let answer: () => void = () => {}
    clearing.held = new Promise<void>((resolve) => (answer = resolve))
    const screen = await asked()
    await fireEvent.click(screen.getByRole('button', { name: t('history.confirmYes') }))
    screen.unmount()
    const next = document.createElement('main')
    document.body.append(next)
    const kept = document.createElement('button')
    document.body.append(kept)
    kept.focus()
    answer()
    await settle()
    expect(document.activeElement).toBe(kept)
    next.remove()
    kept.remove()
  })
})
