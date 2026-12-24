/// The strip a new reader sees above the first screen: what to type, and
/// that dialogue search fills by itself.

import { beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render, waitFor } from '@testing-library/svelte'
import { i18n, t } from './i18n.svelte'
import { examples, FIRST_RUN_OVER, endFirstRun } from './firstRun'
import { held } from './traces'
import { read } from './library.svelte'
import { byTouch } from './reader.svelte'
import FirstRun from './FirstRun.svelte'


vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  history: async () => ({ items: [] }),
  rememberSearch: async () => ({ searches: [] }),
}))

beforeEach(() => {
  localStorage.clear()
  held.searches = []
  i18n.set('en')
})

describe('the first-run strip', () => {
  test('offers an example search in the interface language and says how dialogue fills', async () => {
    i18n.set('ko')
    const screen = render(FirstRun, { onpick: () => {}, readsPages: true })
    for (const example of examples('ko')) {
      expect(await screen.findByRole('button', { name: example.shown })).toBeInTheDocument()
    }
    expect(screen.getByText(t('firstRun.dialogue'))).toBeInTheDocument()
  })

  test('does not promise reading builds the index where it cannot', async () => {
    const screen = render(FirstRun, { onpick: () => {}, readsPages: false })
    await screen.findByRole('button', { name: t('firstRun.close') })
    expect(screen.queryByText(t('firstRun.dialogue'))).toBeNull()
  })

  test('a chip starts its search', async () => {
    const onpick = vi.fn()
    const screen = render(FirstRun, { onpick })
    const [first] = examples('en')
    await fireEvent.click(await screen.findByRole('button', { name: first.shown }))
    expect(onpick).toHaveBeenCalledWith(first.query)
  })

  test('closing it puts it away for good, and says so', async () => {
    const onclose = vi.fn()
    const screen = render(FirstRun, { onpick: () => {}, onclose })
    await fireEvent.click(await screen.findByRole('button', { name: t('firstRun.close') }))
    expect(screen.queryByRole('button', { name: t('firstRun.close') })).toBeNull()
    expect(localStorage.getItem(FIRST_RUN_OVER)).toBe('yes')
    expect(onclose).toHaveBeenCalledOnce()
  })

  test('is not shown once a first search was made', () => {
    endFirstRun()
    const screen = render(FirstRun, { onpick: () => {} })
    expect(screen.queryByRole('button', { name: t('firstRun.close') })).toBeNull()
  })

  test('is not shown to a reader with recent searches', () => {
    held.searches = ['glasses']
    const screen = render(FirstRun, { onpick: () => {} })
    expect(screen.queryByRole('button', { name: t('firstRun.close') })).toBeNull()
  })
})

describe('the examples', () => {
  test.each(['en', 'ko', 'ja'] as const)('are three distinct searches in %s', (locale) => {
    const found = examples(locale)
    expect(found).toHaveLength(3)
    expect(new Set(found.map((example) => example.query)).size).toBe(3)
  })
})

test('is not shown to a reader with reading history', async () => {
  read.note(1, 2, 10)
  const screen = render(FirstRun, { onpick: () => {} })
  await waitFor(() => expect(screen.queryByRole('button', { name: t('firstRun.close') })).toBeNull())
  read.forget()
})

test('is not shown to a reader with reading history, on this start or the next', async () => {
  read.note(1, 2, 10)
  render(FirstRun, { onpick: () => {} })
  await waitFor(() => expect(localStorage.getItem(FIRST_RUN_OVER)).toBe('yes'))
  read.forget()
})

test('shows once the history is known, holding only the sentence while the status answers', async () => {
  const screen = render(FirstRun, { onpick: () => {}, readsPages: false, pagesKnown: false })
  expect(await screen.findByRole('button', { name: t('firstRun.close') })).toBeInTheDocument()
  expect(screen.container.querySelector('section')).not.toHaveAttribute('aria-hidden')
  expect(screen.getByText(t('firstRun.dialogue'))).toHaveClass('placeholder')
  await screen.rerender({ onpick: () => {}, readsPages: false, pagesKnown: true })
  expect(screen.queryByText(t('firstRun.dialogue'))).toBeNull()
})

test('shows the sentence for real once the status says pages are read', async () => {
  const screen = render(FirstRun, { onpick: () => {}, readsPages: false, pagesKnown: false })
  await screen.findByRole('button', { name: t('firstRun.close') })
  await screen.rerender({ onpick: () => {}, readsPages: true, pagesKnown: true })
  expect(screen.getByText(t('firstRun.dialogue'))).not.toHaveClass('placeholder')
})

test('holds no room for the sentence on a touch screen, which does not read pages', async () => {
  byTouch.is = true
  try {
    const screen = render(FirstRun, { onpick: () => {}, readsPages: false, pagesKnown: false })
    await screen.findByRole('button', { name: t('firstRun.close') })
    expect(screen.queryByText(t('firstRun.dialogue'))).toBeNull()
  } finally {
    byTouch.is = false
  }
})
