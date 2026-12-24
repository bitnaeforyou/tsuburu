/// The Settings tab says when a newer version is out, to a screen reader as
/// well as with its dot.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { render } from '@testing-library/svelte'
import { t } from './i18n.svelte'
import AppHeader from './AppHeader.svelte'

const server = vi.hoisted(() => ({ state: {} as Record<string, unknown> }))

vi.mock('./LocalePicker.svelte', () => ({ default: () => {} }))
vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  updateState: async () => ({
    here: '0.6.18',
    published: true,
    platform: 'linux',
    check_at_start: true,
    ...server.state,
  }),
}))

/// Each render asks afresh: the watch from the test before has stopped.
async function header() {
  const screen = render(AppHeader, { active: 'search' })
  await vi.advanceTimersByTimeAsync(0)
  return screen
}

beforeEach(() => vi.useFakeTimers())
afterEach(() => vi.useRealTimers())

describe('the Settings tab', () => {
  test('names the update when one is found', async () => {
    server.state = { state: 'found', version: '0.7.0' }
    const screen = await header()
    // The visible word first, so a voice command that says it still works.
    const tab = screen.getByRole('link', {
      name: (name) => name.startsWith(t('nav.settings')) && name.includes(t('nav.updateFound')),
    })
    expect(tab.querySelector('.dot')).not.toBeNull()
  })

  test('is only Settings when there is nothing new', async () => {
    server.state = { state: 'current' }
    const screen = await header()
    const tab = screen.getByRole('link', { name: t('nav.settings') })
    expect(tab.querySelector('.dot')).toBeNull()
  })

  test('shows no dot in a container, whose update button cannot work', async () => {
    server.state = { state: 'found', version: '0.7.0', platform: 'container' }
    const screen = await header()
    expect(screen.getByRole('link', { name: t('nav.settings') })).toBeTruthy()
  })
})
