/// Adding first-screen and hidden tags, several at once with `or`.

import { tick } from 'svelte'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render } from '@testing-library/svelte'
import { ApiError } from '../lib/api'
import { number, t } from '../lib/i18n.svelte'
import Settings from './Settings.svelte'

/// Stands in for `PUT /api/home`: answers with what it was sent.
const saving = vi.hoisted(() => vi.fn(async (tags: string[]) => ({ tags })))
const stored = vi.hoisted(() => ({ tags: [] as string[] }))
/// Stands in for `PUT /api/hidden`: answers with what it was sent.
const hiding = vi.hoisted(() => vi.fn(async (tags: string[]) => ({ tags })))
const hidden = vi.hoisted(() => ({ tags: [] as string[] }))
/// Stands in for `GET /api/update`; `null` leaves it unanswered.
const updating = vi.hoisted(() => ({ state: null as Record<string, unknown> | null }))
/// Counts the polls of `GET /api/update`.
const askedForUpdate = vi.hoisted(() => vi.fn())
/// Stands in for `PUT /api/update/settings`: answers with the switch as sent.
const switching = vi.hoisted(() =>
  vi.fn(async (on: boolean) => ({
    state: 'current',
    here: '0.6.18',
    published: true,
    platform: 'android',
    check_at_start: on,
  })),
)
/// Stands in for `GET /api/dialogue/stored`; `null` leaves it unanswered.
const kept = vi.hoisted(() => ({
  works: null as { items: never[]; total: number; bytes: number; vectors: number } | null,
}))
/// Stands in for `GET /api/quit`; `null` leaves it unanswered.
const quitting = vi.hoisted(() => ({ available: null as boolean | null }))
/// Stands in for `POST /api/quit`.
const quit = vi.hoisted(() => vi.fn(async () => {}))

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/LocalePicker.svelte', () => ({ default: () => {} }))
vi.mock('../lib/CorpusOffer.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Backup.svelte', () => ({ default: () => {} }))
vi.mock('../lib/api', async (original) => {
  const real = await original<typeof import('../lib/api')>()
  // Every other section stays loading; only the first-screen and hidden tags answer.
  const pending = Object.fromEntries(
    Object.entries(real).map(([name, value]) => [
      name,
      typeof value === 'function' ? () => new Promise(() => {}) : value,
    ]),
  )
  return {
    ...pending,
    ApiError: real.ApiError,
    homeTags: async () => ({ tags: stored.tags }),
    setHomeTags: (tags: string[]) => saving(tags),
    hiddenTags: async () => ({ tags: hidden.tags }),
    setHiddenTags: (tags: string[]) => hiding(tags),
    updateState: () => {
      askedForUpdate()
      return updating.state ? Promise.resolve(updating.state) : new Promise(() => {})
    },
    setCheckAtStart: (on: boolean) => switching(on),
    stored: () => (kept.works ? Promise.resolve(kept.works) : new Promise(() => {})),
    quitState: () =>
      quitting.available === null
        ? new Promise(() => {})
        : Promise.resolve({ available: quitting.available }),
    quit: () => quit(),
  }
})

async function settle() {
  for (let i = 0; i < 5; i++) {
    await Promise.resolve()
    await tick()
  }
}

async function add(draft: string, label = t('home.add')) {
  const screen = render(Settings)
  await settle()
  const input = screen.getByLabelText(label)
  await fireEvent.input(input, { target: { value: draft } })
  await fireEvent.submit(input.closest('form')!)
  await settle()
  return screen
}

describe('adding first-screen tags', () => {
  beforeEach(() => {
    saving.mockClear()
    stored.tags = []
  })

  test('adds every tag joined by or in one save', async () => {
    stored.tags = ['female:glasses']
    await add('tag:uncensored or tag:full_color')
    expect(saving).toHaveBeenCalledTimes(1)
    expect(saving).toHaveBeenCalledWith(['female:glasses', 'tag:uncensored', 'tag:full_color'])
  })

  test('skips tags already chosen', async () => {
    stored.tags = ['tag:uncensored']
    await add('tag:uncensored OR tag:full_color')
    expect(saving).toHaveBeenCalledWith(['tag:uncensored', 'tag:full_color'])
  })

  test('sends nothing when every tag is already chosen', async () => {
    stored.tags = ['a', 'b']
    await add('b or a')
    expect(saving).not.toHaveBeenCalled()
  })

  test('sends nothing for a draft of only or', async () => {
    await add(' or ')
    expect(saving).not.toHaveBeenCalled()
  })
})

describe('adding hidden tags', () => {
  beforeEach(() => {
    hiding.mockClear()
    hidden.tags = []
  })

  test('hides every tag joined by or in one save', async () => {
    hidden.tags = ['yaoi']
    await add('guro or tag:scat', t('hidden.add'))
    expect(hiding).toHaveBeenCalledTimes(1)
    expect(hiding).toHaveBeenCalledWith(['yaoi', 'guro', 'tag:scat'])
  })

  test('skips tags already hidden', async () => {
    hidden.tags = ['guro']
    await add('guro OR yaoi', t('hidden.add'))
    expect(hiding).toHaveBeenCalledWith(['guro', 'yaoi'])
  })

  test('sends nothing when every tag is already hidden', async () => {
    hidden.tags = ['a', 'b']
    await add('b or a', t('hidden.add'))
    expect(hiding).not.toHaveBeenCalled()
  })
})

describe('the update panel', () => {
  const published = { here: '0.6.18', published: true, platform: 'android', check_at_start: true }

  beforeEach(() => {
    stored.tags = []
    hidden.tags = []
  })

  async function panel(state: Record<string, unknown>) {
    updating.state = { ...published, ...state }
    const screen = render(Settings)
    await settle()
    updating.state = null
    return screen
  }

  test('a check that got no answer does not say this is the newest', async () => {
    const screen = await panel({ state: 'check_failed', reason: 'refused' })
    expect(screen.getByText(t('update.checkFailed'))).toBeTruthy()
    expect(screen.queryByText(t('update.none'))).toBeNull()
    expect(screen.getByRole('button', { name: t('update.check') })).toBeTruthy()
  })

  test('says when the network could not be reached', async () => {
    const screen = await panel({ state: 'check_failed', reason: 'network' })
    expect(screen.getByText(t('update.checkOffline'))).toBeTruthy()
    expect(screen.queryByText(t('update.none'))).toBeNull()
  })

  test('says this is the newest only after a check found nothing newer', async () => {
    const screen = await panel({ state: 'current' })
    expect(screen.getByText(t('update.none'))).toBeTruthy()
  })

  test('a state it does not know does not say this is the newest', async () => {
    const screen = await panel({ state: 'some_later_state' })
    expect(screen.queryByText(t('update.none'))).toBeNull()
  })

  test('the check at start can be turned off, and says it is on until then', async () => {
    switching.mockClear()
    const screen = await panel({ state: 'current' })
    const toggle = screen.getByRole('checkbox', { name: t('update.atStart') }) as HTMLInputElement
    expect(toggle.checked).toBe(true)
    await fireEvent.click(toggle)
    await settle()
    expect(switching).toHaveBeenCalledWith(false)
    expect(toggle.checked).toBe(false)
  })

  test('a switch that could not be kept goes back and says why in the reader\'s words', async () => {
    switching.mockClear()
    switching.mockRejectedValueOnce(
      new ApiError('storage', 'the local library is unavailable', 'no_library'),
    )
    const screen = await panel({ state: 'current' })
    const toggle = screen.getByRole('checkbox', { name: t('update.atStart') }) as HTMLInputElement
    await fireEvent.click(toggle)
    await settle()
    expect(switching).toHaveBeenCalledWith(false)
    expect(toggle.checked).toBe(true)
    const alert = screen.getByRole('alert')
    expect(alert.textContent).toBe(t('error.code.no_library'))
    // The English diagnostic is kept, out of the way and marked as English.
    const detail = screen.getByText('the local library is unavailable')
    expect(detail.closest('details')).toBeTruthy()
    expect(detail.getAttribute('lang')).toBe('en')
    expect(toggle.getAttribute('aria-describedby')).toBe(alert.id)
  })

  test('a failure with no named cause says the switch was not kept', async () => {
    switching.mockClear()
    switching.mockRejectedValueOnce(new ApiError('network', 'could not reach the tsuburu server'))
    const screen = await panel({ state: 'current' })
    await fireEvent.click(screen.getByRole('checkbox', { name: t('update.atStart') }))
    await settle()
    expect(screen.getByRole('alert').textContent).toBe(t('settings.failed.atStart'))
  })

  test('the reason goes once the switch is kept', async () => {
    switching.mockClear()
    switching.mockRejectedValueOnce(new Error('no answer'))
    const screen = await panel({ state: 'current' })
    const toggle = screen.getByRole('checkbox', { name: t('update.atStart') }) as HTMLInputElement
    await fireEvent.click(toggle)
    await settle()
    expect(screen.getByRole('alert')).toBeTruthy()
    await fireEvent.click(toggle)
    await settle()
    expect(switching).toHaveBeenCalledTimes(2)
    expect(screen.queryByRole('alert')).toBeNull()
    expect(toggle.hasAttribute('aria-describedby')).toBe(false)
  })

  test('a copy that was built rather than downloaded has no switch to offer', async () => {
    const screen = await panel({ state: 'idle', published: false })
    expect(screen.queryByRole('checkbox', { name: t('update.atStart') })).toBeNull()
  })

  test('says nothing has been asked before a check', async () => {
    const screen = await panel({ state: 'idle' })
    expect(screen.getByText(t('update.unasked'))).toBeTruthy()
    expect(screen.queryByText(t('update.none'))).toBeNull()
  })
})

describe('meaning search', () => {
  test('has no switch while it is not offered', async () => {
    const screen = render(Settings)
    await settle()
    expect(screen.queryByText(t('model.title'))).toBeNull()
    expect(screen.queryByText(t('dialogue.pack'))).toBeNull()
  })

  describe('with passages kept as vectors', () => {
    beforeEach(() => {
      kept.works = { items: [], total: 3, bytes: 2048, vectors: 7 }
    })
    afterEach(() => {
      kept.works = null
    })

    test('does not count passages searchable by meaning', async () => {
      const screen = render(Settings)
      await settle()
      const text = screen.container.textContent ?? ''
      expect(text).toContain(`${number(3)} works`)
      expect(text).not.toContain(t('dialogue.cacheVectors', { n: number(7) }))
    })

    test('has no note over the advanced section', async () => {
      const screen = render(Settings)
      await settle()
      const advanced = screen.container.querySelector('details.advanced')
      expect(advanced).not.toBeNull()
      expect(advanced!.querySelector(':scope > p')).toBeNull()
      expect(advanced!.textContent).not.toContain(t('settings.advancedNote'))
    })
  })
})

describe('quitting', () => {
  beforeEach(() => {
    quit.mockReset()
    quit.mockImplementation(async () => {})
  })
  afterEach(() => {
    quitting.available = null
    vi.useRealTimers()
  })

  test('offers no button before the server says it may', async () => {
    const screen = render(Settings)
    await settle()
    expect(screen.queryByRole('button', { name: t('quit.button') })).toBeNull()
  })

  test('offers no button where the server refuses it', async () => {
    quitting.available = false
    const screen = render(Settings)
    await settle()
    expect(screen.queryByRole('button', { name: t('quit.button') })).toBeNull()
  })

  test('says tsuburu has stopped once it is quit', async () => {
    quitting.available = true
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('quit.button') }))
    await settle()
    expect(quit).toHaveBeenCalledTimes(1)
    expect(screen.getByRole('heading', { name: t('quit.stopped') })).toBeTruthy()
    expect(screen.getByText(t('quit.stoppedNote'))).toBeTruthy()
    expect(screen.queryByRole('heading', { name: t('nav.settings') })).toBeNull()
  })

  test('says to close the window when it did not quit', async () => {
    quitting.available = true
    quit.mockImplementation(async () => {
      throw new Error('refused')
    })
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('quit.button') }))
    await settle()
    expect(screen.getByText(t('quit.failed'))).toBeTruthy()
    expect(screen.queryByRole('heading', { name: t('quit.stopped') })).toBeNull()
  })

  test('sends one quit however often the button is pressed', async () => {
    quitting.available = true
    let answer = () => {}
    quit.mockImplementation(() => new Promise<void>((resolve) => (answer = resolve)))
    const screen = render(Settings)
    await settle()
    const button = screen.getByRole('button', { name: t('quit.button') })
    await fireEvent.click(button)
    await settle()
    expect(button).toHaveProperty('disabled', true)
    await fireEvent.click(button)
    expect(quit).toHaveBeenCalledTimes(1)
    answer()
    await settle()
    expect(screen.getByRole('heading', { name: t('quit.stopped') })).toBeTruthy()
  })

  test('stops asking a server that has stopped', async () => {
    vi.useFakeTimers()
    quitting.available = true
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('quit.button') }))
    await settle()
    askedForUpdate.mockClear()
    await vi.advanceTimersByTimeAsync(10_000)
    expect(askedForUpdate).not.toHaveBeenCalled()
  })
})
