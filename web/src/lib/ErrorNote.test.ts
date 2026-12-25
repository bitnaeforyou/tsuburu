/// What a failure says: the reader's own language first, the server's
/// English diagnostic only when asked for.

import { beforeEach, expect, test } from 'vitest'
import { render } from '@testing-library/svelte'
import { ApiError } from './api'
import { i18n, t } from './i18n.svelte'
import ErrorNote from './ErrorNote.svelte'

beforeEach(() => i18n.set('ko'))

const HINT = 'meta snapshot missing; run `tsuburu import-meta <path>`'

test('shows the interface sentence and keeps the English hint behind details', () => {
  const screen = render(ErrorNote, { error: new ApiError('unsupported', HINT, 'import_meta') })
  expect(screen.getByText(t('error.code.import_meta'))).toBeVisible()

  const details = screen.container.querySelector('details')
  expect(details).not.toBeNull()
  expect(details?.open).toBe(false)
  expect(details?.querySelector('summary')).toHaveTextContent(t('error.details'))
  expect(details).toHaveTextContent(HINT)
  // The summary is in the interface language; only the server's line is English.
  expect(details?.querySelector('p')?.getAttribute('lang')).toBe('en')
  expect(details?.querySelector('summary')?.hasAttribute('lang')).toBe(false)
})

test('folds the hint away for a failure named only by its kind', () => {
  const screen = render(ErrorNote, { error: new ApiError('network', 'connect timed out') })
  expect(screen.getByText(t('error.network'))).toBeVisible()
  expect(screen.container.querySelector('details')).toHaveTextContent('connect timed out')
})

test('folds the hint away when hitomi has changed', () => {
  const screen = render(ErrorNote, { error: new ApiError('format_changed', 'gg.js has no m()') })
  expect(screen.getByText(t('error.changedHint'))).toBeVisible()
  expect(screen.container.querySelector('details')).toHaveTextContent('gg.js has no m()')
})

test('shows the message itself when there is nothing in the reader\'s language to say', () => {
  const screen = render(ErrorNote, { error: new Error('something unexpected') })
  expect(screen.getByText('something unexpected')).toBeVisible()
  expect(screen.container.querySelector('details')).toBeNull()
})

test('alerts with what to know, and leaves the details and retry out of the alert', () => {
  const screen = render(ErrorNote, {
    error: new ApiError('unsupported', HINT, 'import_meta'),
    onretry: () => {},
  })
  const alert = screen.getByRole('alert')
  expect(alert).toHaveTextContent(t('error.generic'))
  expect(alert).toHaveTextContent(t('error.code.import_meta'))
  expect(alert).not.toHaveTextContent(HINT)
  expect(alert.querySelector('details')).toBeNull()
  expect(alert).not.toContainElement(screen.getByRole('button', { name: t('common.retry') }))
})
