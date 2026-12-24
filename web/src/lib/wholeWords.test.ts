/// The places that carry `whole-words`. The stylesheet test in i18n.test.ts
/// shows the class keeps words whole under Japanese; these show the places
/// that need it still have it, so taking the class off one fails here
/// rather than only on a phone (ダウン / ロード in the tab bar).

import { tick } from 'svelte'
import { afterEach, describe, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render } from '@testing-library/svelte'
import { t } from './i18n.svelte'
import AppHeader from './AppHeader.svelte'
import AllResults from './AllResults.svelte'
import History from '../routes/History.svelte'

vi.mock('./LocalePicker.svelte', () => ({ default: () => {} }))
vi.mock('./Card.svelte', () => ({ default: () => {} }))
vi.mock('./DialogueHitList.svelte', () => ({ default: () => {} }))
vi.mock('./library.svelte', () => ({
  library: { load: async () => {} },
  read: { forget: () => {} },
}))
vi.mock('./api', async (original) => {
  const real = await original<typeof import('./api')>()
  return {
    ...real,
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
    search: async () => ({ total: 3, ids: [1, 2, 3], terms: [] }),
  }
})

afterEach(cleanup)

async function settle() {
  for (let i = 0; i < 5; i++) {
    await Promise.resolve()
    await tick()
  }
}

describe('whole-words is on', () => {
  test('every tab name', () => {
    const screen = render(AppHeader, { active: 'search' })
    const tabs = screen.container.querySelectorAll('nav a')
    expect(tabs.length).toBeGreaterThan(0)
    for (const tab of tabs) expect(tab.classList.contains('whole-words')).toBe(true)
  })

  test('the History clear confirm', async () => {
    const screen = render(History)
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('history.clear') }))
    const question = screen.getByText(t('history.confirm'))
    expect(question.closest('.whole-words')).toBe(question.closest('[role="group"]'))
    expect(question.closest('.whole-words')).not.toBeNull()
  })

  test('the History confirm keeps both answers in a group without the question', async () => {
    const screen = render(History)
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('history.clear') }))
    const yes = screen.getByRole('button', { name: t('history.confirmYes') })
    const cancel = screen.getByRole('button', { name: t('common.cancel') })
    const group = yes.parentElement!
    expect(cancel.parentElement).toBe(group)
    expect(group.classList.contains('confirm')).toBe(false)
    expect(group.textContent).not.toContain(t('history.confirm'))
  })

  test('the count and the link in an everywhere-search section head', async () => {
    const screen = render(AllResults, {
      params: {
        query: 'placeholder',
        sort: 'date',
        language: '',
        kind: '',
        scope: 'all',
        mode: 'words',
        order: 'default',
      },
      order: 'default',
      localAvailable: false,
      dialogueAvailable: false,
    })
    await settle()
    const head = screen.container.querySelector('.head')!
    const count = head.querySelector('.muted')!
    const more = head.querySelector('a.more')!
    expect(count.textContent?.trim()).toBe(t('search.results', { n: '3' }))
    expect(count.classList.contains('whole-words')).toBe(true)
    expect(more.classList.contains('whole-words')).toBe(true)
  })
})
