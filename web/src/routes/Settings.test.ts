/// Adding first-screen and hidden tags, several at once with `or`.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { tick } from 'svelte'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render } from '@testing-library/svelte'
import { ApiError } from '../lib/api'
import { i18n, kindName, number, t } from '../lib/i18n.svelte'
import Settings from './Settings.svelte'

const HERE = dirname(fileURLToPath(import.meta.url))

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
  works: null as {
    items: never[]
    total: number
    bytes: number
    vectors: number
    unlisted?: number
    withheld?: number
  } | null,
  /// When set, the list read is refused with it.
  refusal: null as unknown,
  /// Answers handed out one per read, ahead of `refusal` and `works`.
  answers: [] as Promise<unknown>[],
}))
/// Counts how often the list of kept works is asked for.
const listing = vi.hoisted(() => vi.fn())
/// Stands in for `GET /api/quit`; `null` leaves it unanswered.
const quitting = vi.hoisted(() => ({ available: null as boolean | null }))
/// Stands in for `POST /api/quit`.
const quit = vi.hoisted(() => vi.fn(async () => {}))
/// Whether meaning search is offered; off, as it ships, unless a test turns it on.
const meaning = vi.hoisted(() => ({ offered: false }))
/// Stand in for the model switch, its poll, the pack form and the hand-over;
/// each test that uses one gives it an answer.
const modelPoll = vi.hoisted(() => vi.fn((): Promise<unknown> => new Promise(() => {})))
const modelSwitch = vi.hoisted(() => vi.fn((): Promise<unknown> => new Promise(() => {})))
const packSave = vi.hoisted(() => vi.fn((): Promise<unknown> => new Promise(() => {})))
const handingOver = vi.hoisted(() => vi.fn((_names: string[]): Promise<unknown> => new Promise(() => {})))
/// Stands in for `GET /api/dialogue/shards`: the names offered, how many
/// withdrawn files were removed since the last export, and how many could
/// not be removed.
const shardFiles = vi.hoisted(() => ({ names: [] as string[], removed: 0, withdrawn: 0 }))
/// Stands in for `GET /api/dialogue/old-shards`; `refusal`, when set, is
/// what the next count is refused with.
const oldFiles = vi.hoisted(() => ({ names: [] as string[], refusal: null as unknown }))
/// Stands in for `GET /api/handoff`.
const handoffMode = vi.hoisted(() => ({ mode: 'reveal' as 'reveal' | 'share' }))
/// Stand in for `POST /api/dialogue/old-shards/remove` and `POST /api/dialogue/export`.
const removingOld = vi.hoisted(() => vi.fn((_names: string[]): Promise<unknown> => new Promise(() => {})))
const exporting = vi.hoisted(() => vi.fn((): Promise<unknown> => new Promise(() => {})))
/// Stands in for `GET /api/dialogue/status`; `null` leaves it unanswered.
const indexing = vi.hoisted(() => ({ status: null as Record<string, unknown> | null }))
/// Stand in for `DELETE /api/dialogue/stored/{id}` and `DELETE /api/dialogue/stored`.
const forgettingOne = vi.hoisted(() => vi.fn((_id: number): Promise<unknown> => new Promise(() => {})))
const forgettingRead = vi.hoisted(() => vi.fn((): Promise<unknown> => new Promise(() => {})))
/// Stands in for `POST /api/dialogue/import-shard`: refuses a file named
/// with Hangul, takes any other.
const importingShard = vi.hoisted(() =>
  vi.fn(async (file: File) => {
    if (/[\uac00-\ud7a3]/.test(file.name)) throw new Error('refused')
    return { added: 3, skipped: 1 }
  }),
)
/// Stands in for `POST /api/dialogue/import`: says it started from the folder sent.
const importingArtifact = vi.hoisted(() =>
  vi.fn(async (directory: string) => ({ directory, chunks_total: 12 })),
)
/// Stands in for `PUT /api/dialogue/settings`.
const grinding = vi.hoisted(() => vi.fn((_settings: unknown): Promise<unknown> => new Promise(() => {})))

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/LocalePicker.svelte', () => ({ default: () => {} }))
vi.mock('../lib/CorpusOffer.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Backup.svelte', () => ({ default: () => {} }))
vi.mock('../lib/meaning', () => ({
  get meaningSearchOffered() {
    return meaning.offered
  },
}))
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
    stored: () => {
      listing()
      const answer = kept.answers.shift()
      if (answer) return answer
      if (kept.refusal) return Promise.reject(kept.refusal)
      return kept.works ? Promise.resolve(kept.works) : new Promise(() => {})
    },
    quitState: () =>
      quitting.available === null
        ? new Promise(() => {})
        : Promise.resolve({ available: quitting.available }),
    quit: () => quit(),
    modelState: () => modelPoll(),
    enableModel: () => modelSwitch(),
    disableModel: () => modelSwitch(),
    getPack: async () => ({ url: '', model: '' }),
    setPack: () => packSave(),
    handoffState: async () => ({ handoff: handoffMode.mode }),
    // As the server answers it: the list says nothing of how many works a
    // file holds, only the export's own answer does.
    storedShards: async () => ({
      directory: 'shards',
      files: shardFiles.names.map((name) => ({ name, bytes: 1024, galleries: 0 })),
      removed: shardFiles.removed,
      withdrawn: shardFiles.withdrawn,
    }),
    handOverShards: (names: string[]) => handingOver(names),
    oldShards: async () => {
      if (oldFiles.refusal) {
        const refusal = oldFiles.refusal
        oldFiles.refusal = null
        throw refusal
      }
      return { files: oldFiles.names.map((name) => ({ name, bytes: 20, modified: '1' })) }
    },
    removeOldShards: (files: { name: string }[]) => removingOld(files.map((file) => file.name)),
    exportShards: () => exporting(),
    dialogueStatus: () => (indexing.status ? Promise.resolve(indexing.status) : new Promise(() => {})),
    updateGrinder: (settings: unknown) => grinding(settings),
    forget: (id: number) => forgettingOne(id),
    forgetRead: () => forgettingRead(),
    importShard: (file: File) => importingShard(file),
    importArtifact: (directory: string) => importingArtifact(directory),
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

  // The version row does not wrap, so a sentence inside it takes the room
  // its title needs and squeezes that title to one word a line.
  test('on an iPhone the re-sign line sits under the version text, not beside it', async () => {
    const screen = await panel({ state: 'found', version: '9.9.9', platform: 'ios' })
    const resign = screen.getByText(t('update.resign'))
    const found = screen.getByText(t('update.found', { version: '9.9.9' }))
    expect(resign.closest('.row')).toBeNull()
    expect(found.closest('.row')).toBeTruthy()
    expect(found.compareDocumentPosition(resign) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(screen.queryByRole('button', { name: t('update.check') })).toBeNull()
    expect(screen.queryByRole('button', { name: t('update.get', { version: '9.9.9' }) })).toBeNull()
  })

  test('elsewhere a found update is offered beside the version text', async () => {
    const screen = await panel({ state: 'found', version: '9.9.9' })
    const get = screen.getByRole('button', { name: t('update.get', { version: '9.9.9' }) })
    expect(get.closest('.row')).toBeTruthy()
    expect(screen.queryByText(t('update.resign'))).toBeNull()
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

describe('the other Settings controls say why they failed', () => {
  afterEach(() => {
    meaning.offered = false
    shardFiles.names = []
    modelPoll.mockReset()
    modelPoll.mockImplementation(() => new Promise(() => {}))
    modelSwitch.mockReset()
    modelSwitch.mockImplementation(() => new Promise(() => {}))
    packSave.mockReset()
    packSave.mockImplementation(() => new Promise(() => {}))
    handingOver.mockReset()
    handingOver.mockImplementation(() => new Promise(() => {}))
    vi.useRealTimers()
  })

  const off = { state: 'off', supported: true, kept: true, bytes: 0 }

  test('the model switch says the switch did not go through', async () => {
    meaning.offered = true
    modelPoll.mockResolvedValue(off)
    modelSwitch.mockRejectedValueOnce(new ApiError('network', 'could not reach the tsuburu server'))
    const screen = render(Settings)
    await settle()
    const button = screen.getByRole('button', { name: t('model.turnOn') })
    await fireEvent.click(button)
    await settle()
    const alert = screen.getByRole('alert')
    expect(alert.textContent).toBe(t('settings.failed.model'))
    expect(button.getAttribute('aria-describedby')).toBe(alert.id)
  })

  test('a failed poll of the model raises no alert, and leaves a failed switch\'s line', async () => {
    vi.useFakeTimers()
    meaning.offered = true
    modelPoll.mockResolvedValue(off)
    const screen = render(Settings)
    await settle()
    modelPoll.mockRejectedValue(new ApiError('network', 'could not reach the tsuburu server'))
    const polledBefore = modelPoll.mock.calls.length
    await vi.advanceTimersByTimeAsync(3000)
    expect(modelPoll.mock.calls.length, 'the failing poll ran').toBeGreaterThan(polledBefore)
    expect(screen.queryByRole('alert')).toBeNull()

    modelSwitch.mockRejectedValueOnce(new Error('no answer'))
    await fireEvent.click(screen.getByRole('button', { name: t('model.turnOn') }))
    await settle()
    expect(screen.getByRole('alert').textContent).toBe(t('settings.failed.model'))
    modelPoll.mockResolvedValue(off)
    const polledAfterSwitch = modelPoll.mock.calls.length
    await vi.advanceTimersByTimeAsync(3000)
    expect(modelPoll.mock.calls.length, 'a later poll ran').toBeGreaterThan(polledAfterSwitch)
    expect(screen.getByRole('alert').textContent).toBe(t('settings.failed.model'))
  })

  test('the pack form keeps its own sentence over a vague kind', async () => {
    meaning.offered = true
    packSave.mockRejectedValueOnce(new ApiError('bad_request', 'that gallery has no stored text'))
    const screen = render(Settings)
    await settle()
    const save = screen.getByRole('button', { name: t('dialogue.packSave') })
    await fireEvent.submit(save.closest('form')!)
    await settle()
    const alert = screen.getByRole('alert')
    expect(alert.textContent).toBe(t('settings.failed.pack'))
    expect(save.getAttribute('aria-describedby')).toBe(alert.id)
    expect(screen.getByText('that gallery has no stored text').getAttribute('lang')).toBe('en')
  })

  test('the pack form names a dialogue index that could not be opened', async () => {
    meaning.offered = true
    packSave.mockRejectedValueOnce(
      new ApiError('unsupported', 'the dialogue index could not be opened', 'no_dialogue'),
    )
    const screen = render(Settings)
    await settle()
    await fireEvent.submit(screen.getByRole('button', { name: t('dialogue.packSave') }).closest('form')!)
    await settle()
    expect(screen.getByRole('alert').textContent).toBe(t('error.code.no_dialogue'))
  })

  test.each([
    ['bad_request', 'no_embedder_url'],
    ['unsupported', 'no_embeddings'],
    ['network', 'saved_embedder_unreachable'],
    ['network', 'saved_embedder_refused'],
    ['bad_request', 'bad_embedder_url'],
  ] as const)('the pack form names a %s refusal coded %s', async (kind, code) => {
    meaning.offered = true
    packSave.mockRejectedValueOnce(new ApiError(kind, 'English detail', code))
    const screen = render(Settings)
    await settle()
    await fireEvent.submit(screen.getByRole('button', { name: t('dialogue.packSave') }).closest('form')!)
    await settle()
    expect(screen.getByRole('alert').textContent).toBe(t(`error.code.${code}`))
  })

  test('a failed hand-over is described only on the button that was pressed', async () => {
    shardFiles.names = ['a.tsd', 'b.tsd']
    handingOver.mockRejectedValueOnce(
      new ApiError('unsupported', 'no such file', 'no_handoff'),
    )
    const screen = render(Settings)
    await settle()
    const [first, second] = screen.getAllByRole('button', { name: t('handoff.reveal') })
    const all = screen.getByRole('button', { name: t('handoff.revealAll', { n: 2 }) })
    await fireEvent.click(first)
    await settle()
    expect(handingOver).toHaveBeenCalledWith(['a.tsd'])
    const alert = screen.getByRole('alert')
    expect(alert.textContent).toBe(t('error.code.no_handoff'))
    expect(first.getAttribute('aria-describedby')).toBe(alert.id)
    expect(second.hasAttribute('aria-describedby')).toBe(false)
    expect(all.hasAttribute('aria-describedby')).toBe(false)
  })

  test('a hand-over of every file that fails is described on that button', async () => {
    shardFiles.names = ['a.tsd', 'b.tsd']
    handingOver.mockRejectedValueOnce(new ApiError('unsupported', 'the share sheet failed'))
    const screen = render(Settings)
    await settle()
    const all = screen.getByRole('button', { name: t('handoff.revealAll', { n: 2 }) })
    await fireEvent.click(all)
    await settle()
    const alert = screen.getByRole('alert')
    expect(alert.textContent).toBe(t('settings.failed.handoff'))
    expect(all.getAttribute('aria-describedby')).toBe(alert.id)
    for (const button of screen.getAllByRole('button', { name: t('handoff.reveal') })) {
      expect(button.hasAttribute('aria-describedby')).toBe(false)
    }
  })

  test('a storage failure with no named cause says the database could not be read', async () => {
    switching.mockClear()
    switching.mockRejectedValueOnce(new ApiError('storage', 'disk full'))
    updating.state = {
      state: 'current',
      here: '0.6.18',
      published: true,
      platform: 'android',
      check_at_start: true,
    }
    const screen = render(Settings)
    await settle()
    const toggle = screen.getByRole('checkbox', { name: t('update.atStart') })
    await fireEvent.click(toggle)
    await settle()
    const alert = screen.getByRole('alert')
    expect(alert.textContent).toBe(t('error.storage'))
    expect(toggle.getAttribute('aria-describedby')).toBe(alert.id)
    updating.state = null
  })
})

// The title is a work's own text inside an interface sentence, so it says
// its script: a Korean title under the Japanese interface breaks at spaces.
describe('the work being indexed', () => {
  const indexingStatus = (title: string) => ({
    supported: true,
    recognition: true,
    status: {
      running: true,
      current: 1,
      current_title: title,
      pages_per_second: 1,
      last_error: null,
      galleries_this_session: 0,
    },
  })

  // The store refuses every later write once one failed, so the sweep stops
  // and the reader is told what brings it back, in their own language.
  test('says to start tsuburu again once the index could not be saved', async () => {
    const stopped = indexingStatus('A placeholder title')
    indexing.status = {
      ...stopped,
      status: {
        ...stopped.status,
        running: false,
        current: null,
        needs_restart: true,
        last_error: 'could not store gallery 1: disk full',
      },
    }
    try {
      const screen = render(Settings)
      await settle()
      expect(screen.getByText(t('dialogue.restartToIndex'))).toBeInTheDocument()
    } finally {
      indexing.status = null
    }
  })

  // Once the store refuses writes, a change shown as made would be lost on the
  // restart the screen asks for.
  test('a setting the store would not save stays as it was and says so', async () => {
    const shown = indexingStatus('A placeholder title')
    indexing.status = {
      ...shown,
      settings: {
        enabled: true,
        language: 'korean',
        kinds: ['doujinshi', 'manga'],
        bytes_per_second: 1024 * 1024,
        reindex_imported: false,
        read_indexing: true,
      },
    }
    grinding.mockClear()
    grinding.mockRejectedValueOnce(
      new ApiError('storage', 'could not write: disk full', 'index_storage'),
    )
    try {
      const screen = render(Settings)
      await settle()
      const reading = screen.getByRole('checkbox', { name: t('dialogue.readIndexing') })
      await fireEvent.click(reading)
      await settle()

      expect(grinding).toHaveBeenCalledWith(expect.objectContaining({ read_indexing: false }))
      // The same box, put back, so keyboard focus stays where the reader left it.
      expect(screen.getByRole('checkbox', { name: t('dialogue.readIndexing') })).toBe(reading)
      expect(reading).toBeChecked()
      expect(screen.getByText(t('error.code.index_storage'))).toBeInTheDocument()
    } finally {
      indexing.status = null
    }
  })

  // The sweep needs at least one kind, so the last one cannot be unticked;
  // the box has to say so rather than show off while it still counts.
  test('the last ticked kind stays ticked and nothing is sent', async () => {
    const shown = indexingStatus('A placeholder title')
    indexing.status = {
      ...shown,
      settings: {
        enabled: true,
        language: 'korean',
        kinds: ['doujinshi'],
        bytes_per_second: 1024 * 1024,
        reindex_imported: false,
        read_indexing: true,
      },
    }
    grinding.mockClear()
    try {
      const screen = render(Settings)
      await settle()
      const last = screen.getByRole('checkbox', { name: kindName('doujinshi') })
      await fireEvent.click(last)
      await settle()
      expect(grinding).not.toHaveBeenCalled()
      expect(last).toBeChecked()
    } finally {
      indexing.status = null
    }
  })

  // A block body loses its leading whitespace, so the separator before the
  // title has to stay in an expression for the line to read as it did.
  test.each(['en', 'ko', 'ja'] as const)('keeps the spaced dash before the title in %s', async (locale) => {
    const title = '자리표시 제목'
    i18n.set(locale)
    indexing.status = indexingStatus(title)
    try {
      const screen = render(Settings)
      await settle()
      const line = screen.getByText(title).parentElement?.textContent?.replace(/\s+/g, ' ')
      expect(line).toContain(`${t('dialogue.indexingNow', { id: 1 })} — ${title} · `)
    } finally {
      indexing.status = null
      i18n.set('en')
    }
  })

  test.each([
    { title: '자리표시 제목', tag: 'ko' },
    { title: 'プレースホルダーの題', tag: 'ja' },
    { title: 'A placeholder title', tag: null },
  ])('marks a title in $tag', async ({ title, tag }) => {
    indexing.status = indexingStatus(title)
    try {
      const screen = render(Settings)
      await settle()
      const said = screen.getByText(title)
      expect(said.classList.contains('content-lang')).toBe(true)
      expect(said.getAttribute('lang')).toBe(tag)
    } finally {
      indexing.status = null
    }
  })
})

// A tag the reader typed in, shown back in its chip, carries the `lang` of
// its script, so Hangul keeps whole words under the Japanese interface.
describe('the chosen tag chips', () => {
  test.each([
    { tag: '여성:자리표시자', lang: 'ko' },
    { tag: 'female:glasses', lang: null },
  ])('mark $tag by its script', async ({ tag, lang }) => {
    stored.tags = [tag]
    const screen = render(Settings)
    await settle()
    const chip = [...screen.container.querySelectorAll('.chips span')].find(
      (span) => span.textContent === tag,
    )
    expect(chip?.classList.contains('content-lang')).toBe(true)
    expect(chip?.getAttribute('lang')).toBe(lang)
    stored.tags = []
  })
})

// Deleting is the reader's own call, so a refusal is said where they made it
// rather than leaving the list as it was without a word.
describe('deleting what reading kept', () => {
  const works = {
    items: [{ id: 1, pages: 2, lines: 4, bytes: 2048, finished_at: 1, from_reading: true, imported: false }],
    total: 1,
    bytes: 2048,
    vectors: 0,
  }

  test('a refused delete of one work says it is still kept', async () => {
    kept.works = works as never
    forgettingOne.mockClear()
    forgettingOne.mockRejectedValueOnce(new Error('Failed to fetch'))
    try {
      const screen = render(Settings)
      await settle()
      const asked = listing.mock.calls.length
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forget') }))
      await settle()
      expect(forgettingOne).toHaveBeenCalledWith(1)
      expect(screen.getByRole('alert').textContent).toBe(t('settings.failed.forget'))
      expect(listing.mock.calls.length, 'the list is read again').toBeGreaterThan(asked)
    } finally {
      kept.works = null
    }
  })

  test('a store that refuses to delete everything says what failed', async () => {
    kept.works = works as never
    forgettingRead.mockClear()
    forgettingRead.mockRejectedValueOnce(new ApiError('storage', 'disk full', 'index_storage'))
    try {
      const screen = render(Settings)
      await settle()
      const asked = listing.mock.calls.length
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
      await settle()
      expect(forgettingRead).toHaveBeenCalled()
      // Deleting goes one work at a time, so some may be gone already.
      expect(screen.getByRole('alert').textContent).toBe(
        `${t('settings.failed.forget')} ${t('error.code.index_storage')}`,
      )
      expect(listing.mock.calls.length, 'the list is read again').toBeGreaterThan(asked)
    } finally {
      kept.works = null
    }
  })

  // The fault that refused the delete usually refuses the read too, and
  // "Nothing yet" would say the read text is gone while all of it is kept.
  test('a list that cannot be read again after a refused delete stays as it was', async () => {
    kept.works = works as never
    forgettingRead.mockClear()
    forgettingRead.mockRejectedValueOnce(new ApiError('storage', 'disk full', 'index_storage'))
    try {
      const screen = render(Settings)
      await settle()
      kept.refusal = new ApiError('storage', 'disk full', 'index_storage')
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
      await settle()
      expect(screen.getByRole('button', { name: t('dialogue.forget') })).toBeInTheDocument()
      expect(screen.queryByText(t('dialogue.cacheEmpty'))).toBeNull()
      const said = screen.getAllByRole('alert').map((alert) => alert.textContent)
      expect(said).toContain(`${t('settings.failed.forget')} ${t('error.code.index_storage')}`)
      expect(said).toContain(`${t('settings.failed.cacheList')} ${t('error.code.index_storage')}`)
    } finally {
      kept.works = null
      kept.refusal = null
    }
  })

  // The list route walks every job record, so on a phone with a large index
  // it can take a while; until it answers nothing is known either way.
  test('a list read that has not answered says nothing about what is kept', async () => {
    const screen = render(Settings)
    await settle()
    expect(screen.queryByText(t('dialogue.cacheEmpty'))).toBeNull()
    expect(screen.queryByRole('button', { name: t('dialogue.forget') })).toBeNull()
  })

  test('a list that could not be read can be asked for again', async () => {
    kept.refusal = new Error('Failed to fetch')
    try {
      const screen = render(Settings)
      await settle()
      const retry = screen
        .getAllByRole('button', { name: t('common.retry') })
        .find((button: HTMLElement) => button.getAttribute('aria-describedby') === 'cache-list-failure')
      if (!retry) throw new Error('the failure line offers no retry')
      kept.refusal = null
      kept.works = works as never
      await fireEvent.click(retry)
      await settle()
      expect(screen.getByRole('button', { name: t('dialogue.forget') })).toBeInTheDocument()
      expect(screen.queryByText(t('settings.failed.cacheList'))).toBeNull()
    } finally {
      kept.works = null
      kept.refusal = null
    }
  })

  test('a work deleted is not listed when the list cannot be read again', async () => {
    kept.works = works as never
    forgettingOne.mockClear()
    forgettingOne.mockResolvedValueOnce(undefined)
    try {
      const screen = render(Settings)
      await settle()
      kept.refusal = new Error('Failed to fetch')
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forget') }))
      await settle()
      expect(forgettingOne).toHaveBeenCalledWith(1)
      expect(screen.queryByRole('button', { name: t('dialogue.forget') })).toBeNull()
      expect(screen.getByRole('alert').textContent).toBe(t('settings.failed.cacheList'))
    } finally {
      kept.works = null
      kept.refusal = null
    }
  })

  test('everything deleted is not listed when the list cannot be read again', async () => {
    kept.works = works as never
    forgettingRead.mockClear()
    forgettingRead.mockResolvedValueOnce(undefined)
    try {
      const screen = render(Settings)
      await settle()
      kept.refusal = new Error('Failed to fetch')
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
      await settle()
      expect(forgettingRead).toHaveBeenCalled()
      expect(screen.queryByRole('button', { name: t('dialogue.forget') })).toBeNull()
      expect(screen.queryByRole('button', { name: t('dialogue.forgetAll') })).toBeNull()
      expect(screen.getByRole('alert').textContent).toBe(t('settings.failed.cacheList'))
    } finally {
      kept.works = null
      kept.refusal = null
    }
  })

  // The delete removes every shard file an export wrote, so offering one
  // afterwards would hand over a file that is gone.
  test('exported files are no longer offered once everything is deleted', async () => {
    kept.works = works as never
    shardFiles.names = ['a.tsd']
    forgettingRead.mockClear()
    forgettingRead.mockResolvedValueOnce(undefined)
    try {
      const screen = render(Settings)
      await settle()
      expect(screen.getByRole('link', { name: 'a.tsd' })).toBeInTheDocument()
      expect(screen.getByText(t('dialogue.forgetTakesExports'))).toBeInTheDocument()
      expect(screen.getByText(t('dialogue.exportReplaces'))).toBeInTheDocument()
      shardFiles.names = []
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
      await settle()
      expect(forgettingRead).toHaveBeenCalled()
      expect(screen.queryByRole('link', { name: 'a.tsd' })).toBeNull()
    } finally {
      kept.works = null
      shardFiles.names = []
    }
  })

  test('a list that was read and holds nothing says so', async () => {
    kept.works = { items: [], total: 0, bytes: 0, vectors: 0 }
    try {
      const screen = render(Settings)
      await settle()
      expect(screen.getByText(t('dialogue.cacheEmpty'))).toBeInTheDocument()
      expect(screen.queryByText(t('dialogue.cacheLoading'))).toBeNull()
    } finally {
      kept.works = null
    }
  })

  // With read indexing off nothing is listed, yet what reading left of the
  // works opened is counted, and "Delete all of it" removes the part it can.
  test.each(['en', 'ko', 'ja'] as const)(
    'works kept out with nothing listed are counted and can be deleted, in %s',
    async (locale) => {
      i18n.set(locale)
      kept.works = { items: [], total: 0, bytes: 0, vectors: 0, unlisted: 2, withheld: 1 }
      forgettingRead.mockClear()
      forgettingRead.mockResolvedValueOnce(undefined)
      try {
        const screen = render(Settings)
        await settle()
        expect(screen.getByText(t('dialogue.keptOut', { n: number(3) }))).toBeInTheDocument()
        expect(screen.queryByText(t('dialogue.cacheEmpty'))).toBeNull()

        await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
        expect(screen.getByText(t('dialogue.forgetKeptOutConfirm'))).toBeInTheDocument()
        kept.works = { items: [], total: 0, bytes: 0, vectors: 0, unlisted: 0, withheld: 1 }
        await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
        await settle()

        expect(forgettingRead).toHaveBeenCalledTimes(1)
        // The withheld work with sweep text stays out and stays counted, and
        // the delete has nothing left to take.
        expect(screen.getByText(t('dialogue.keptOut', { n: number(1) }))).toBeInTheDocument()
        expect(screen.queryByRole('button', { name: t('dialogue.forgetAll') })).toBeNull()
      } finally {
        kept.works = null
        i18n.set('en')
      }
    },
  )

  // An earlier export holding a work the reader made theirs since is
  // removed; Settings says so in one line until the next export.
  test.each(['en', 'ko', 'ja'] as const)(
    'removed export files are counted until the next export, in %s',
    async (locale) => {
      i18n.set(locale)
      shardFiles.names = ['a.tsd']
      shardFiles.removed = 2
      exporting.mockImplementationOnce(async () => ({
        directory: 'shards',
        files: [{ name: 'c.tsd', bytes: 1024, galleries: 3 }],
        removed: 0,
        withdrawn: 0,
      }))
      try {
        const screen = render(Settings)
        await settle()
        const line = t('dialogue.removedExports', { n: number(2) })
        expect(screen.getByText(line)).toBeInTheDocument()
        expect(screen.getByRole('link', { name: 'a.tsd' })).toBeInTheDocument()

        await fireEvent.click(screen.getByRole('button', { name: t('dialogue.export') }))
        await settle()

        expect(screen.queryByText(line)).toBeNull()
      } finally {
        shardFiles.names = []
        shardFiles.removed = 0
        i18n.set('en')
      }
    },
  )

  test('nothing is said about removed or withdrawn files when there are none', async () => {
    shardFiles.names = ['a.tsd']
    try {
      const screen = render(Settings)
      await settle()
      expect(screen.getByRole('link', { name: 'a.tsd' })).toBeInTheDocument()
      for (const key of ['dialogue.removedExports', 'dialogue.withdrawnExports'] as const) {
        expect(screen.queryByText(t(key, { n: number(0) }))).toBeNull()
        expect(document.body.textContent).not.toContain(t(key, { n: number(1) }))
      }
    } finally {
      shardFiles.names = []
    }
  })

  // A withdrawn file that could not be removed is said apart, and the delete
  // removes it as well, so it alone still offers the delete.
  test('withdrawn files that could not be removed are said and still offer the delete', async () => {
    kept.works = { items: [], total: 0, bytes: 0, vectors: 0, unlisted: 0, withheld: 0 }
    shardFiles.withdrawn = 1
    try {
      const screen = render(Settings)
      await settle()
      expect(screen.getByText(t('dialogue.withdrawnExports', { n: number(1) }))).toBeInTheDocument()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      expect(screen.getByText(t('dialogue.forgetExportsConfirm'))).toBeInTheDocument()
    } finally {
      kept.works = null
      shardFiles.withdrawn = 0
    }
  })

  // The server removes the export files that held a deleted work, so the
  // list is read again rather than left offering them.
  test('a single delete reads the shard list again', async () => {
    kept.works = works as never
    shardFiles.names = ['a.tsd']
    forgettingOne.mockClear()
    forgettingOne.mockResolvedValueOnce(undefined)
    try {
      const screen = render(Settings)
      await settle()
      expect(screen.getByRole('link', { name: 'a.tsd' })).toBeInTheDocument()
      shardFiles.names = []
      shardFiles.removed = 1

      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forget') }))
      await settle()

      expect(forgettingOne).toHaveBeenCalledWith(1)
      expect(screen.queryByRole('link', { name: 'a.tsd' })).toBeNull()
      expect(screen.getByText(t('dialogue.removedExports', { n: number(1) }))).toBeInTheDocument()
    } finally {
      kept.works = null
      shardFiles.names = []
      shardFiles.removed = 0
    }
  })

  test('a refused hand-over reads the shard list again', async () => {
    shardFiles.names = ['a.tsd', 'b.tsd']
    handingOver.mockRejectedValueOnce(new ApiError('bad_request', 'not a shard tsuburu exported'))
    try {
      const screen = render(Settings)
      await settle()
      shardFiles.names = ['b.tsd']
      shardFiles.removed = 1

      await fireEvent.click(screen.getAllByRole('button', { name: t('handoff.reveal') })[0])
      await settle()

      expect(handingOver).toHaveBeenCalledWith(['a.tsd'])
      expect(screen.queryByRole('link', { name: 'a.tsd' })).toBeNull()
      expect(screen.getByRole('link', { name: 'b.tsd' })).toBeInTheDocument()
      expect(screen.getByText(t('dialogue.removedExports', { n: number(1) }))).toBeInTheDocument()
    } finally {
      shardFiles.names = []
      shardFiles.removed = 0
    }
  })

  // A download is a link, so a refusal is not seen by the page; the list read
  // again on the press says what is still offered. How many works a file
  // holds, which only the export's answer says, is kept for a file still
  // listed.
  test('pressing a download reads the shard list again and keeps the counts', async () => {
    exporting.mockImplementationOnce(async () => ({
      directory: 'shards',
      files: [
        { name: 'a.tsd', bytes: 1024, galleries: 3 },
        { name: 'b.tsd', bytes: 1024, galleries: 4 },
      ],
      removed: 0,
      withdrawn: 0,
    }))
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.export') }))
      await settle()
      shardFiles.names = ['b.tsd']
      shardFiles.removed = 1
      const link = screen.getByRole('link', { name: 'a.tsd' })
      link.addEventListener('click', (event) => event.preventDefault())

      await fireEvent.click(link)
      await settle()

      expect(screen.queryByRole('link', { name: 'a.tsd' })).toBeNull()
      expect(document.body.textContent).toContain(t('common.galleries', { n: 4 }))
      expect(screen.getByText(t('dialogue.removedExports', { n: number(1) }))).toBeInTheDocument()
    } finally {
      shardFiles.names = []
      shardFiles.removed = 0
    }
  })

  test('with nothing listed, kept out or exported, nothing is offered to delete', async () => {
    kept.works = { items: [], total: 0, bytes: 0, vectors: 0, unlisted: 0, withheld: 0 }
    try {
      const screen = render(Settings)
      await settle()
      expect(screen.getByText(t('dialogue.cacheEmpty'))).toBeInTheDocument()
      expect(screen.queryByRole('button', { name: t('dialogue.forgetAll') })).toBeNull()
    } finally {
      kept.works = null
    }
  })

  test('the first list read says it is under way', async () => {
    const screen = render(Settings)
    await settle()
    expect(screen.getByText(t('dialogue.cacheLoading'))).toBeInTheDocument()
  })

  // After the read-mark repair one press can take every work swept before
  // the upgrade, so the confirmation says how much before it is pressed.
  test.each(['en', 'ko', 'ja'] as const)('the delete confirmation in %s names what goes', async (locale) => {
    i18n.set(locale)
    kept.works = { ...works, total: 20000, bytes: 150 * 1048576 } as never
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      const asked = t('dialogue.forgetConfirm', { works: number(20000), size: '150.0 MB' })
      expect(asked).toContain(number(20000))
      expect(screen.getByText(asked)).toBeInTheDocument()
    } finally {
      kept.works = null
      i18n.set('en')
    }
  })

  test('the delete confirmation takes focus to Cancel, and Escape takes it back', async () => {
    kept.works = works as never
    try {
      const screen = render(Settings)
      await settle()
      const ask = screen.getByRole('button', { name: t('dialogue.forgetAll') })
      ask.focus()
      await fireEvent.click(ask)
      await settle()
      expect(ask, 'the question takes the place of the button').not.toBeInTheDocument()
      expect(screen.getByRole('button', { name: t('dialogue.forgetYes') })).toBeInTheDocument()
      expect(document.activeElement).toBe(screen.getByRole('button', { name: t('common.cancel') }))

      await fireEvent.keyDown(document.activeElement!, { key: 'Escape' })
      await settle()
      expect(screen.queryByRole('button', { name: t('dialogue.forgetYes') })).toBeNull()
      expect(document.activeElement).toBe(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
    } finally {
      kept.works = null
    }
  })

  test('Cancel on the delete confirmation goes back to the button that asked', async () => {
    kept.works = works as never
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('common.cancel') }))
      await settle()
      expect(document.activeElement).toBe(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
    } finally {
      kept.works = null
    }
  })

  test('deleting everything leaves focus on the list heading', async () => {
    kept.works = works as never
    forgettingRead.mockClear()
    forgettingRead.mockResolvedValueOnce(undefined)
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await settle()
      kept.works = { items: [], total: 0, bytes: 0, vectors: 0 } as never
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
      await settle()
      expect(screen.getByText(t('dialogue.cacheEmpty'))).toBeInTheDocument()
      expect(document.activeElement).toBe(screen.getByRole('heading', { name: t('dialogue.cache') }))
    } finally {
      kept.works = null
    }
  })

  test('the delete confirmation is a group named by its question', async () => {
    kept.works = works as never
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await settle()
      const question = screen.container.querySelector('#forget-all-question')?.textContent?.trim()
      expect(question).toContain('(')
      const group = screen.getByRole('group', { name: question })
      expect(group).toContainElement(screen.getByRole('button', { name: t('common.cancel') }))
      expect(group).toContainElement(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
      expect(group).toContainElement(document.activeElement as HTMLElement)
    } finally {
      kept.works = null
    }
  })

  test('a refused delete of everything takes focus that fell to the page to Cancel', async () => {
    kept.works = works as never
    forgettingRead.mockClear()
    let refuse: (cause: unknown) => void = () => {}
    forgettingRead.mockReturnValueOnce(new Promise<undefined>((_resolve, reject) => (refuse = reject)))
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
      await settle()
      // Focus the reader let fall to the page meanwhile.
      ;(document.activeElement as HTMLElement | null)?.blur()
      refuse(new ApiError('storage', 'disk full', 'index_storage'))
      await settle()
      expect(screen.getByRole('button', { name: t('dialogue.forgetYes') }), 'the question stands').toBeInTheDocument()
      expect(document.activeElement).toBe(screen.getByRole('button', { name: t('common.cancel') }))
    } finally {
      kept.works = null
    }
  })

  test('deleting everything when the list still holds works leaves focus on the delete button', async () => {
    kept.works = works as never
    forgettingRead.mockClear()
    forgettingRead.mockResolvedValueOnce(undefined)
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
      await settle()
      expect(screen.getByRole('button', { name: t('dialogue.forget') }), 'the re-read still lists a work').toBeInTheDocument()
      expect(document.activeElement).toBe(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
    } finally {
      kept.works = null
    }
  })

  test('Cancel and Escape do nothing while the delete of everything runs', async () => {
    kept.works = works as never
    forgettingRead.mockClear()
    let finish: (value: undefined) => void = () => {}
    forgettingRead.mockReturnValueOnce(new Promise<undefined>((resolve) => (finish = resolve)))
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
      await settle()
      const cancel = screen.getByRole('button', { name: t('common.cancel') })
      expect(cancel.getAttribute('aria-disabled'), 'Cancel is busy').toBe('true')
      expect((cancel as HTMLButtonElement).disabled, 'a busy Cancel stays focusable').toBe(false)
      await fireEvent.keyDown(cancel, { key: 'Escape' })
      await settle()
      await fireEvent.click(cancel)
      await settle()
      expect(screen.getByRole('button', { name: t('dialogue.forgetYes') }), 'the question stands').toBeInTheDocument()
      expect(document.activeElement).toBe(cancel)
      kept.works = { items: [], total: 0, bytes: 0, vectors: 0 } as never
      finish(undefined)
      await settle()
      expect(screen.getByText(t('dialogue.cacheEmpty'))).toBeInTheDocument()
    } finally {
      kept.works = null
    }
  })

  test('"Yes, delete" keeps focus while the delete of everything runs and takes no second press', async () => {
    kept.works = works as never
    forgettingRead.mockClear()
    let finish: (value: undefined) => void = () => {}
    forgettingRead.mockReturnValueOnce(new Promise<undefined>((resolve) => (finish = resolve)))
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await settle()
      const yes = screen.getByRole('button', { name: t('dialogue.forgetYes') }) as HTMLButtonElement
      yes.focus()
      await fireEvent.click(yes)
      await settle()
      expect(yes.getAttribute('aria-disabled'), 'the answer is busy').toBe('true')
      expect(yes.disabled, 'a busy answer stays focusable').toBe(false)
      expect(document.activeElement).toBe(yes)
      await fireEvent.click(yes)
      await settle()
      expect(forgettingRead).toHaveBeenCalledTimes(1)
      finish(undefined)
      await settle()
    } finally {
      kept.works = null
    }
  })

  test('a delete of one work leaves Cancel and Escape working on the open question', async () => {
    kept.works = works as never
    forgettingOne.mockClear()
    forgettingRead.mockClear()
    let finish: (value: undefined) => void = () => {}
    forgettingOne.mockReturnValueOnce(new Promise<undefined>((resolve) => (finish = resolve)))
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forget') }))
      await settle()
      const cancel = screen.getByRole('button', { name: t('common.cancel') })
      expect(cancel, 'Cancel is not busy').not.toHaveAttribute('aria-disabled')
      expect(screen.getByRole('button', { name: t('dialogue.forgetYes') }).getAttribute('aria-disabled')).toBe('true')
      await fireEvent.keyDown(cancel, { key: 'Escape' })
      await settle()
      expect(screen.queryByRole('button', { name: t('dialogue.forgetYes') }), 'the question is gone').toBeNull()
      // Busy, but focusable, so the focus sent back to it lands.
      const ask = screen.getByRole('button', { name: t('dialogue.forgetAll') }) as HTMLButtonElement
      expect(document.activeElement).toBe(ask)
      expect(ask.getAttribute('aria-disabled')).toBe('true')
      await fireEvent.click(ask)
      await settle()
      expect(screen.queryByRole('button', { name: t('dialogue.forgetYes') }), 'a busy ask opens nothing').toBeNull()
      expect(forgettingRead).not.toHaveBeenCalled()
      finish(undefined)
      await settle()
      // Drawn again: the list emptied and was read back in the meantime.
      expect(screen.getByRole('button', { name: t('dialogue.forgetAll') })).not.toHaveAttribute('aria-disabled')
    } finally {
      kept.works = null
    }
  })

  test('a refusal in Japanese runs its two sentences together', async () => {
    i18n.set('ja')
    kept.works = works as never
    forgettingRead.mockClear()
    forgettingRead.mockRejectedValueOnce(new ApiError('storage', 'disk full', 'index_storage'))
    try {
      const screen = render(Settings)
      await settle()
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
      await settle()
      expect(screen.getByRole('alert').textContent).toBe(
        `${t('settings.failed.forget')}${t('error.code.index_storage')}`,
      )
    } finally {
      kept.works = null
      i18n.set('en')
    }
  })

  // A slow read answered after a later one must not bring back a work the
  // reader deleted in between.
  test('a retry is busy while it reads, keeps focus, and a stale answer is dropped', async () => {
    kept.works = works as never
    forgettingOne.mockClear()
    forgettingOne.mockRejectedValueOnce(new Error('Failed to fetch'))
    const deferred = () => {
      let answer: (value: unknown) => void = () => {}
      const promise = new Promise<unknown>((resolve) => (answer = resolve))
      return { promise, answer }
    }
    try {
      const screen = render(Settings)
      await settle()
      kept.refusal = new Error('Failed to fetch')
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forget') }))
      await settle()
      kept.refusal = null
      const retry = () =>
        screen
          .getAllByRole('button', { name: t('common.retry') })
          .find((button: HTMLElement) => button.getAttribute('aria-describedby') === 'cache-list-failure')
      expect(retry()).toBeDefined()
      expect(retry(), 'an idle retry carries no busy mark').not.toHaveAttribute('aria-disabled')

      const slow = deferred()
      kept.answers.push(slow.promise)
      ;(retry() as HTMLElement).focus()
      await fireEvent.click(retry() as HTMLElement)
      await settle()
      expect(retry()?.getAttribute('aria-disabled'), 'the retry is busy').toBe('true')
      expect((retry() as HTMLButtonElement).disabled, 'a busy retry stays focusable').toBe(false)
      expect(document.activeElement, 'focus stays on the retry').toBe(retry())
      expect(retry(), 'the retry is the button the busy rule styles').toHaveClass('retry')
      const readsBefore = listing.mock.calls.length
      await fireEvent.click(retry() as HTMLElement)
      await settle()
      expect(listing.mock.calls.length, 'a busy retry starts no second read').toBe(readsBefore)

      const quick = deferred()
      kept.answers.push(quick.promise)
      forgettingOne.mockResolvedValueOnce(undefined)
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forget') }))
      await settle()
      quick.answer({ items: [], total: 0, bytes: 0, vectors: 0 })
      await settle()
      slow.answer(works)
      await settle()
      expect(screen.queryByRole('button', { name: t('dialogue.forget') })).toBeNull()
      expect(screen.getByText(t('dialogue.cacheEmpty'))).toBeInTheDocument()
    } finally {
      kept.works = null
      kept.refusal = null
      kept.answers.length = 0
    }
  })

  test('a retry that reads the list moves focus to the list heading', async () => {
    kept.refusal = new Error('Failed to fetch')
    try {
      const screen = render(Settings)
      await settle()
      kept.refusal = null
      kept.works = works as never
      const retry = screen
        .getAllByRole('button', { name: t('common.retry') })
        .find((button: HTMLElement) => button.getAttribute('aria-describedby') === 'cache-list-failure')
      ;(retry as HTMLElement).focus()
      await fireEvent.click(retry as HTMLElement)
      await settle()
      expect(retry, 'the retry is gone once the list is read').not.toBeInTheDocument()
      expect(document.activeElement).toBe(screen.getByRole('heading', { name: t('dialogue.cache') }))
    } finally {
      kept.works = null
      kept.refusal = null
    }
  })

  // A pointer click has a `detail` above 0; Chromium and the Android WebView
  // focus the tapped button, WebKit does not.
  test('a tapped retry does not move focus to a heading scrolled out of view', async () => {
    kept.refusal = new Error('Failed to fetch')
    try {
      const screen = render(Settings)
      await settle()
      kept.refusal = null
      kept.works = works as never
      const heading = screen.getByRole('heading', { name: t('dialogue.cache') })
      vi.spyOn(heading, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, -600, 200, 30))
      const focusing = vi.spyOn(heading, 'focus')
      const retry = screen
        .getAllByRole('button', { name: t('common.retry') })
        .find((button: HTMLElement) => button.getAttribute('aria-describedby') === 'cache-list-failure')
      ;(retry as HTMLElement).focus()
      await fireEvent.click(retry as HTMLElement, { detail: 1 })
      await settle()
      expect(retry, 'the list is read').not.toBeInTheDocument()
      expect(focusing).not.toHaveBeenCalled()
    } finally {
      kept.works = null
      kept.refusal = null
    }
  })

  test('a tapped retry moves focus to a heading in view without scrolling', async () => {
    kept.refusal = new Error('Failed to fetch')
    try {
      const screen = render(Settings)
      await settle()
      kept.refusal = null
      kept.works = works as never
      const heading = screen.getByRole('heading', { name: t('dialogue.cache') })
      vi.spyOn(heading, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 100, 200, 30))
      const focusing = vi.spyOn(heading, 'focus')
      const retry = screen
        .getAllByRole('button', { name: t('common.retry') })
        .find((button: HTMLElement) => button.getAttribute('aria-describedby') === 'cache-list-failure')
      // WebKit leaves a tapped button unfocused.
      ;(document.activeElement as HTMLElement | null)?.blur()
      await fireEvent.click(retry as HTMLElement, { detail: 1 })
      await settle()
      expect(focusing).toHaveBeenCalledWith({ preventScroll: true })
      expect(document.activeElement).toBe(heading)
    } finally {
      kept.works = null
      kept.refusal = null
    }
  })

  test('a retry from the keyboard moves focus to the heading even out of view', async () => {
    kept.refusal = new Error('Failed to fetch')
    try {
      const screen = render(Settings)
      await settle()
      kept.refusal = null
      kept.works = works as never
      const heading = screen.getByRole('heading', { name: t('dialogue.cache') })
      vi.spyOn(heading, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, -600, 200, 30))
      const focusing = vi.spyOn(heading, 'focus')
      const retry = screen
        .getAllByRole('button', { name: t('common.retry') })
        .find((button: HTMLElement) => button.getAttribute('aria-describedby') === 'cache-list-failure')
      ;(retry as HTMLElement).focus()
      await fireEvent.click(retry as HTMLElement, { detail: 0 })
      await settle()
      expect(focusing).toHaveBeenCalledWith({ preventScroll: false })
      expect(document.activeElement).toBe(heading)
    } finally {
      kept.works = null
      kept.refusal = null
    }
  })

  test('a retry leaves focus on a control the reader moved to during the read', async () => {
    kept.refusal = new Error('Failed to fetch')
    let answer: (value: unknown) => void = () => {}
    try {
      const screen = render(Settings)
      await settle()
      kept.refusal = null
      kept.answers.push(new Promise<unknown>((resolve) => (answer = resolve)))
      const retry = screen
        .getAllByRole('button', { name: t('common.retry') })
        .find((button: HTMLElement) => button.getAttribute('aria-describedby') === 'cache-list-failure')
      ;(retry as HTMLElement).focus()
      await fireEvent.click(retry as HTMLElement)
      await settle()
      const elsewhere = screen.getAllByRole('textbox')[0]
      elsewhere.focus()
      answer(works)
      await settle()
      expect(retry, 'the list is read').not.toBeInTheDocument()
      expect(document.activeElement).toBe(elsewhere)
    } finally {
      kept.refusal = null
      kept.answers.length = 0
    }
  })

  test('a retry whose read a later one replaced does not move focus', async () => {
    kept.works = works as never
    forgettingOne.mockClear()
    forgettingOne.mockRejectedValueOnce(new Error('Failed to fetch'))
    let answerRetry: (value: unknown) => void = () => {}
    try {
      const screen = render(Settings)
      await settle()
      kept.refusal = new Error('Failed to fetch')
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forget') }))
      await settle()
      kept.refusal = null
      const retry = screen
        .getAllByRole('button', { name: t('common.retry') })
        .find((button: HTMLElement) => button.getAttribute('aria-describedby') === 'cache-list-failure')
      kept.answers.push(new Promise<unknown>((resolve) => (answerRetry = resolve)))
      ;(retry as HTMLElement).focus()
      await fireEvent.click(retry as HTMLElement)
      await settle()
      forgettingOne.mockResolvedValueOnce(undefined)
      kept.answers.push(Promise.resolve({ items: [], total: 0, bytes: 0, vectors: 0 }))
      await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forget') }))
      await settle()
      expect(retry, 'the later read drew the list').not.toBeInTheDocument()
      ;(document.activeElement as HTMLElement | null)?.blur()
      answerRetry(works)
      await settle()
      expect(document.activeElement).toBe(document.body)
    } finally {
      kept.works = null
      kept.refusal = null
      kept.answers.length = 0
    }
  })

  test('a retry says it is reading, and a failure that repeats is said again', async () => {
    kept.refusal = new Error('Failed to fetch')
    let answer: (value: unknown) => void = () => {}
    try {
      const screen = render(Settings)
      await settle()
      const busyLine = () =>
        screen.getAllByRole('status').find((line: HTMLElement) => line.classList.contains('sr-only'))
      expect(busyLine(), 'the busy line is in the page before the read').toBeDefined()
      expect(busyLine()?.textContent).toBe('')
      const failureLine = () => screen.container.querySelector('#cache-list-failure')
      const first = failureLine()
      expect(first?.textContent).toBe(t('settings.failed.cacheList'))
      const details = () => failureLine()?.parentElement?.querySelector('details')
      const openedDetails = details()
      if (!openedDetails) throw new Error('the failure line has no Details')
      openedDetails.open = true

      kept.answers.push(new Promise<unknown>((resolve, reject) => (answer = (cause) => reject(cause))))
      const retry = screen
        .getAllByRole('button', { name: t('common.retry') })
        .find((button: HTMLElement) => button.getAttribute('aria-describedby') === 'cache-list-failure')
      await fireEvent.click(retry as HTMLElement)
      await settle()
      expect(busyLine()?.textContent).toBe(t('dialogue.cacheLoading'))

      answer(new Error('Failed to fetch'))
      await settle()
      expect(busyLine()?.textContent).toBe('')
      const second = failureLine()
      expect(second?.textContent).toBe(t('settings.failed.cacheList'))
      expect(second, 'the same sentence is drawn anew, so it is spoken again').not.toBe(first)
      expect(details(), 'Details is not drawn anew').toBe(openedDetails)
      expect(openedDetails.open, 'Details the reader opened stays open').toBe(true)
    } finally {
      kept.refusal = null
      kept.answers.length = 0
    }
  })

  // The components' own CSS is not loaded in the DOM under test, so the busy
  // look is checked against the source. Each pattern follows its selector's
  // present spelling; a rewrite of the rule that keeps its effect may need it
  // updated. History's confirm holds focus while busy the same way.
  test.each([
    ['Settings.svelte', /\.export\[aria-disabled='true'\]\s*\{([^}]*)\}/, 'text'],
    ['History.svelte', /\.choices \[aria-disabled='true'\]\s*\{([^}]*)\}/, 'muted'],
  ])('a busy button in %s is dimmed without opacity and takes no hover or press', (file, selector, role) => {
    const app = readFileSync(join(HERE, '..', 'app.css'), 'utf8')
    const disabled = app.match(/^button:disabled\s*\{[^}]*opacity:\s*([\d.]+)/m)
    expect(disabled, "the app's disabled look has an opacity").not.toBeNull()
    const strength = `${Number(disabled![1]) * 100}%`
    const busy = readFileSync(join(HERE, file), 'utf8').match(selector)
    expect(busy, 'the busy button has its own rule').not.toBeNull()
    const rule = busy![1]
    // `opacity` would dim the focus ring the busy button holds as well.
    expect(rule).not.toMatch(/opacity/)
    // The label follows its own colour where `color-mix()` exists, and
    // takes the role it has today below iOS 16.2.
    expect(rule).toContain(`color: rgb(var(--${role}-rgb) / ${strength});`)
    expect(rule).toContain(`color: color-mix(in srgb, currentColor ${strength}, transparent)`)
    expect(rule).toContain(`border-color: rgb(var(--edge-rgb) / ${strength})`)
    expect(rule).toContain(`background-color: rgb(var(--surface-rgb) / ${strength})`)
    expect(rule).toMatch(/pointer-events:\s*none/)
    // The app's press scale matches `:active` from a held Space too.
    expect(rule).toMatch(/scale:\s*none/)
  })

  test.each([
    [
      'Settings.svelte',
      [
        ".forget-all[aria-disabled='true']",
        ".forget-confirm [aria-disabled='true']",
        ".retry[aria-disabled='true']",
        ".export[aria-disabled='true']",
      ],
    ],
    ['History.svelte', [".choices [aria-disabled='true']"]],
  ])('a busy button in %s keeps a busy look in forced colours', (file, selectors) => {
    const source = readFileSync(join(HERE, file), 'utf8')
    const forced = source.match(/@media \(forced-colors: active\)\s*\{([^{}]*)\{([^}]*)\}/)
    expect(forced, 'the busy rule has a forced-colours fallback').not.toBeNull()
    for (const selector of selectors) expect(forced![1]).toContain(selector)
    expect(forced![2]).toMatch(/(?:^|[\s;])color:\s*GrayText/)
    expect(forced![2]).toMatch(/border-color:\s*GrayText/)
  })

  test('the busy delete button and the busy answers on a confirmation take the busy look', () => {
    const source = readFileSync(join(HERE, 'Settings.svelte'), 'utf8')
    expect(source).toMatch(
      /\.forget-all\[aria-disabled='true'\],\s*\.forget-confirm \[aria-disabled='true'\],\s*\.retry\[aria-disabled='true'\],\s*\.export\[aria-disabled='true'\]\s*\{/,
    )
  })

  // The question may wrap at mid widths; Cancel must not go to a line of
  // its own, away from the answer it pairs with.
  test('the two answers on a confirmation sit in one box that does not wrap', () => {
    const source = readFileSync(join(HERE, 'Settings.svelte'), 'utf8')
    const box = source.match(/\.forget-confirm \.choices\s*\{([^}]*)\}/)
    expect(box, 'the answers have their own box').not.toBeNull()
    expect(box![1]).toMatch(/display:\s*flex/)
    expect(box![1]).not.toMatch(/flex-wrap/)
  })

  test('a list that cannot be read is not shown as empty', async () => {
    kept.refusal = new Error('Failed to fetch')
    try {
      const screen = render(Settings)
      await settle()
      expect(screen.queryByText(t('dialogue.cacheEmpty'))).toBeNull()
      expect(screen.getByRole('alert').textContent).toBe(t('settings.failed.cacheList'))
    } finally {
      kept.refusal = null
    }
  })
})

describe('shard files tsuburu did not export', () => {
  const OLD = ['dialogue-1-2-0123456789abcdef.tsd', 'dialogue-3-4-0123456789abcdef.tsd']

  afterEach(() => {
    oldFiles.names = []
    oldFiles.refusal = null
    handoffMode.mode = 'reveal'
    shardFiles.names = []
    kept.works = null
    removingOld.mockReset()
    removingOld.mockImplementation(() => new Promise(() => {}))
    exporting.mockReset()
    exporting.mockImplementation(() => new Promise(() => {}))
  })

  const removeButton = (n: number) => ({ name: t('dialogue.removeOldExports', { n: number(n) }) })
  const question = (n: number) => ({ name: t('dialogue.removeOldConfirm', { n: number(n) }) })

  test('nothing is said about them when there are none', async () => {
    const screen = render(Settings)
    await settle()
    expect(screen.queryByText(t('dialogue.oldExports', { n: number(0) }))).toBeNull()
    expect(screen.queryByRole('button', removeButton(0))).toBeNull()
  })

  test('they are counted, and the answer removes exactly the files counted when it was asked', async () => {
    oldFiles.names = [...OLD]
    removingOld.mockImplementationOnce(async (names: string[]) => {
      oldFiles.names = oldFiles.names.filter((name) => !names.includes(name))
      return { removed: names.length }
    })
    const screen = render(Settings)
    await settle()
    expect(screen.getByText(t('dialogue.oldExports', { n: number(2) }))).toBeInTheDocument()

    await fireEvent.click(screen.getByRole('button', removeButton(2)))
    await settle()
    expect(screen.getByRole('group', question(2))).toBeInTheDocument()
    expect(document.activeElement).toBe(screen.getByRole('button', { name: t('common.cancel') }))

    // A file that turns up after the question opened is not part of the answer.
    oldFiles.names = [...OLD, 'dialogue-5-6-0123456789abcdef.tsd']
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.removeOldYes') }))
    await settle()

    expect(removingOld).toHaveBeenCalledWith(OLD)
    expect(screen.queryByRole('group', question(2))).toBeNull()
    expect(document.activeElement, 'the button is still there for what is left').toBe(
      screen.getByRole('button', removeButton(1)),
    )
    expect(screen.getByRole('button', removeButton(1))).toBeInTheDocument()
  })

  test('Escape takes the question back, but not while the removal runs', async () => {
    oldFiles.names = [...OLD]
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', removeButton(2)))
    await settle()
    const cancel = screen.getByRole('button', { name: t('common.cancel') })
    await fireEvent.keyDown(cancel, { key: 'Escape' })
    await settle()
    expect(screen.queryByRole('group', question(2))).toBeNull()
    expect(document.activeElement).toBe(screen.getByRole('button', removeButton(2)))

    await fireEvent.click(screen.getByRole('button', removeButton(2)))
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.removeOldYes') }))
    await settle()
    const busyCancel = screen.getByRole('button', { name: t('common.cancel') })
    expect(busyCancel.getAttribute('aria-disabled')).toBe('true')
    await fireEvent.keyDown(busyCancel, { key: 'Escape' })
    await fireEvent.click(busyCancel)
    await settle()
    expect(screen.getByRole('group', question(2))).toBeInTheDocument()
  })

  test('"Remove" keeps focus while the removal runs and takes no second press', async () => {
    oldFiles.names = [...OLD]
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', removeButton(2)))
    await settle()
    const yes = screen.getByRole('button', { name: t('dialogue.removeOldYes') }) as HTMLButtonElement
    yes.focus()
    await fireEvent.click(yes)
    await settle()
    expect(yes.getAttribute('aria-disabled')).toBe('true')
    expect(yes.disabled, 'a busy answer stays focusable').toBe(false)
    expect(document.activeElement).toBe(yes)
    await fireEvent.click(yes)
    await settle()
    expect(removingOld).toHaveBeenCalledTimes(1)
  })

  test('an export clears the line a failed hand-over left', async () => {
    shardFiles.names = ['a.tsd']
    handingOver.mockRejectedValueOnce(new ApiError('unsupported', 'no such file', 'no_handoff'))
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('handoff.reveal') }))
    await settle()
    expect(screen.getByRole('alert').textContent).toBe(t('error.code.no_handoff'))
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.export') }))
    await settle()
    expect(screen.queryByRole('alert'), 'the old failure is gone').toBeNull()
  })

  test('the folder an import started from is said back in the script it was typed in', async () => {
    const screen = render(Settings)
    await settle()
    const input = screen.getByLabelText(t('dialogue.directory'), { selector: 'input' })
    await fireEvent.input(input, { target: { value: '/자료/말뭉치' } })
    await fireEvent.submit(input.closest('form')!)
    await settle()
    const folder = screen.getByText('/자료/말뭉치')
    expect(folder.getAttribute('lang')).toBe('ko')
    expect(folder.parentElement!.textContent).toBe(
      t('dialogue.artifactStarted', { chunks: number(12), directory: '/자료/말뭉치' }),
    )
  })

  test('an imported file and a refused one are named as the files are called', async () => {
    const screen = render(Settings)
    await settle()
    const input = document.querySelector('input[type="file"][accept=".tsd"]') as HTMLInputElement
    const files = [new File(['x'], '大事な行.tsd'), new File(['y'], '저장본.tsd')]
    Object.defineProperty(input, 'files', { value: files, configurable: true })
    await fireEvent.change(input)
    await settle()
    const korean = screen.getByText('저장본.tsd')
    expect(korean.getAttribute('lang')).toBe('ko')
    expect(screen.getByText('大事な行.tsd').getAttribute('lang')).toBe('ja')
    const region = korean.closest('[role="status"]')!
    expect(region.textContent).toBe(
      `${t('dialogue.shardImported', { file: '大事な行.tsd', added: 3, skipped: 1 })} · 저장본.tsd: refused`,
    )
  })

  // The new files may be written while an earlier one could not be removed,
  // so the list is read again whatever the export answered.
  test('a failed export reads the list of exported files again', async () => {
    exporting.mockImplementationOnce(async () => {
      shardFiles.names = ['b.tsd']
      throw new ApiError('storage', '1 shard files could not be removed and are still there')
    })
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.export') }))
    await settle()
    expect(screen.getByRole('link', { name: 'b.tsd' })).toBeInTheDocument()
  })

  test('a background-only export refused for an unreadable reading history says what to do', async () => {
    exporting.mockRejectedValueOnce(new ApiError('unavailable', 'the reading history could not be read', 'history_unread'))
    const screen = render(Settings)
    await settle()
    // Present before the answer, so a screen reader speaks the text put in it.
    const regions = screen.getAllByRole('status')
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.export') }))
    await settle()
    const said = regions.map((region) => region.textContent)
    expect(said).toContain(t('error.code.history_unread'))
  })

  test('the export result region takes no visible room until it holds a result', async () => {
    exporting.mockRejectedValueOnce(new ApiError('unavailable', 'the reading history could not be read', 'history_unread'))
    const screen = render(Settings)
    await settle()
    const silent = screen.getAllByRole('status').filter((region) => !region.textContent)
    expect(silent.length).toBeGreaterThan(0)
    for (const region of silent) expect(region).toHaveClass('sr-only')
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.export') }))
    await settle()
    const result = screen.getAllByRole('status').find((region) => region.textContent === t('error.code.history_unread'))
    expect(result).not.toHaveClass('sr-only')
  })

  test('the Export button keeps focus while the export runs and takes no second press', async () => {
    let finish: (value: unknown) => void = () => {}
    exporting.mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)))
    const screen = render(Settings)
    await settle()
    const button = screen.getByRole('button', { name: t('dialogue.export') })
    button.focus()
    await fireEvent.click(button)
    await settle()

    expect(document.activeElement).toBe(button)
    expect(button.getAttribute('aria-disabled')).toBe('true')
    await fireEvent.click(button)
    expect(exporting).toHaveBeenCalledTimes(1)
    finish({ directory: '/shards', files: [] })
    await settle()
    expect(button.getAttribute('aria-disabled')).toBeNull()
  })

  const shareHeading = () =>
    [...document.querySelectorAll('h2')].find((heading) => heading.textContent === t('dialogue.share')) as HTMLElement

  test('removing every old file takes focus to the heading and says how many went', async () => {
    oldFiles.names = [...OLD]
    removingOld.mockImplementationOnce(async (names: string[]) => {
      oldFiles.names = oldFiles.names.filter((name) => !names.includes(name))
      return { removed: names.length }
    })
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', removeButton(2)))
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.removeOldYes') }))
    await settle()

    expect(screen.queryByRole('button', removeButton(2))).toBeNull()
    expect(shareHeading().getAttribute('tabindex')).toBe('-1')
    expect(document.activeElement).toBe(shareHeading())
    const said = screen.getAllByRole('status').map((region) => region.textContent)
    expect(said).toContain(t('dialogue.removedOld', { n: number(2) }))
  })

  test('a failed removal keeps focus in the question, says so, and counts only what is left', async () => {
    oldFiles.names = [...OLD]
    removingOld.mockImplementationOnce(async () => {
      oldFiles.names = [OLD[1]]
      throw new ApiError('storage', '1 shard files could not be removed', 'index_storage')
    })
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', removeButton(2)))
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.removeOldYes') }))
    await settle()

    expect(screen.getByRole('alert').textContent).toContain(t('settings.failed.removeOldExports'))
    expect(screen.getByRole('group', question(1))).toBeInTheDocument()
    expect(document.activeElement).toBe(screen.getByRole('button', { name: t('common.cancel') }))

    removingOld.mockImplementationOnce(async () => ({ removed: 1 }))
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.removeOldYes') }))
    expect(removingOld).toHaveBeenLastCalledWith([OLD[1]])
  })

  test('a count that cannot be read says so, not that a removal failed', async () => {
    oldFiles.names = [...OLD]
    const screen = render(Settings)
    await settle()
    oldFiles.refusal = new ApiError('storage', 'the folder could not be read')
    await fireEvent.click(screen.getByRole('button', removeButton(2)))
    await settle()

    const alert = screen.getByRole('alert').textContent ?? ''
    expect(alert).toContain(t('settings.failed.oldExportsRead'))
    expect(alert).not.toContain(t('settings.failed.removeOldExports'))
    expect(screen.queryByRole('group', question(2))).toBeNull()
    expect(removingOld).not.toHaveBeenCalled()
  })

  test('a count that finds none by the time it is asked takes focus to the heading and says so', async () => {
    oldFiles.names = [...OLD]
    const screen = render(Settings)
    await settle()
    oldFiles.names = []
    await fireEvent.click(screen.getByRole('button', removeButton(2)))
    await settle()

    expect(screen.queryByRole('button', removeButton(2))).toBeNull()
    expect(document.activeElement).toBe(shareHeading())
    expect(screen.getByText(t('dialogue.noOldLeft'))).toHaveAttribute('role', 'status')
  })

  test('on a phone the lines about exported and old files name no folder', async () => {
    handoffMode.mode = 'share'
    oldFiles.names = [...OLD]
    kept.works = { items: [], total: 0, bytes: 0, vectors: 0 }
    shardFiles.names = ['a.tsd']
    const screen = render(Settings)
    await settle()

    expect(screen.getByText(t('dialogue.oldExportsHere', { n: number(2) }))).toBeInTheDocument()
    expect(screen.getByText(t('dialogue.exportReplacesHere'))).toBeInTheDocument()
    expect(screen.getByText(t('dialogue.forgetTakesExportsHere'))).toBeInTheDocument()
    expect(screen.queryByText(t('dialogue.oldExports', { n: number(2) }))).toBeNull()
    expect(screen.queryByText(t('dialogue.exportReplaces'))).toBeNull()
  })

  // The export's answer is the only one that says how many works a file
  // holds; reading the list again would wipe that out.
  test('the number of works in each exported file stays once the export settles', async () => {
    exporting.mockImplementationOnce(async () => ({
      directory: 'shards',
      files: [{ name: 'c.tsd', bytes: 1024, galleries: 3 }],
    }))
    const screen = render(Settings)
    await settle()
    shardFiles.names = ['c.tsd']
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.export') }))
    await settle()
    expect(screen.getByRole('link', { name: 'c.tsd' }).parentElement?.textContent).toContain(
      t('common.galleries', { n: 3 }),
    )
  })

  test('a delete that leaves exported files says the lines are gone and how many files are left', async () => {
    kept.works = {
      items: [{ id: 1, pages: 2, lines: 4, bytes: 2048, finished_at: 1, from_reading: true, imported: false }],
      total: 1,
      bytes: 2048,
      vectors: 0,
    } as never
    shardFiles.names = ['a.tsd']
    forgettingRead.mockClear()
    forgettingRead.mockRejectedValueOnce(
      new ApiError('storage', 'what was read is deleted, but 1 exported shard files', 'exports_left'),
    )
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetYes') }))
    await settle()

    const alert = screen.getByRole('alert').textContent ?? ''
    expect(alert).toContain(t('settings.failed.forgetExportsLeft', { n: number(1) }))
    expect(alert).not.toContain(t('settings.failed.forget'))
  })

  test('the delete is still offered while exported files remain and nothing read is kept', async () => {
    kept.works = { items: [], total: 0, bytes: 0, vectors: 0 }
    shardFiles.names = ['a.tsd']
    const screen = render(Settings)
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: t('dialogue.forgetAll') }))
    expect(screen.getByText(t('dialogue.forgetExportsConfirm'))).toBeInTheDocument()
  })
})
