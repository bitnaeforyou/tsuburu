/// The first-run strip before the reading history has answered. A file of
/// its own: the history is asked once per program, and every other test
/// finds it already answered.

import { expect, test, vi } from 'vitest'
import { render } from '@testing-library/svelte'
import { i18n, t } from './i18n.svelte'
import FirstRun from './FirstRun.svelte'

const history = vi.hoisted(() => {
  let answer: (found: { items: never[] }) => void = () => {}
  const pending = new Promise<{ items: never[] }>((resolve) => (answer = resolve))
  return { pending, answer: (found: { items: never[] }) => answer(found) }
})

vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  history: () => history.pending,
  rememberSearch: async () => ({ searches: [] }),
}))

test('holds its place unseen while the history answers', async () => {
  localStorage.clear()
  i18n.set('en')
  const screen = render(FirstRun, { onpick: () => {} })
  const strip = screen.container.querySelector('section')
  expect(strip).toHaveAttribute('aria-hidden', 'true')
  expect(screen.queryByRole('button', { name: t('firstRun.close') })).toBeNull()

  history.answer({ items: [] })
  expect(await screen.findByRole('button', { name: t('firstRun.close') })).toBeInTheDocument()
  expect(screen.container.querySelector('section')).toBe(strip)
  expect(strip).not.toHaveAttribute('aria-hidden')
})
