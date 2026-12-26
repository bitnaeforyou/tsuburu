/// Back from a work to the search across every source: the card waits for
/// the statuses that decide its sections, but not for long, and only on the
/// entry that has those sections.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { cleanup, render } from '@testing-library/svelte'
import { keepPlace } from '../lib/place'
import { forget } from '../lib/results.svelte'
import { defaultSearch, type SearchState } from '../lib/router'
import Search from './Search.svelte'

const status = vi.hoisted(() => ({
  /** Settles the dialogue status that is out, when the case wants it to. */
  answer: (() => {}) as () => void,
  pending: true,
  /** From where on a tag search page waits until the case ends. */
  hangFrom: Infinity,
  held: [] as ((cause: unknown) => void)[],
  /** Settles the snapshot status, when `localLate` held it back. */
  answerLocal: (() => {}) as () => void,
  localLate: false,
}))

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/SearchBar.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', async () => await import('../testing/CardStub.svelte'))
vi.mock('../lib/CorpusOffer.svelte', async () => await import('../testing/CorpusOfferStub.svelte'))
vi.mock('../lib/FirstRun.svelte', async () => await import('../testing/FirstRunStub.svelte'))
vi.mock('../lib/DialogueHitList.svelte', () => ({ default: () => {} }))
vi.mock('../lib/library.svelte', () => ({ library: { load: async () => {} } }))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  metaStatus: () =>
    new Promise((resolve) => {
      if (!status.localLate) return resolve({ available: false })
      status.answerLocal = () => resolve({ available: true })
    }),
  // With recognition on, this asks hitomi, and may take many seconds.
  dialogueStatus: () =>
    new Promise((resolve) => {
      const answered = { supported: true, recognition: true, counts: { pending: 0, done: 0, failed: 0 } }
      if (!status.pending) resolve(answered)
      status.answer = () => resolve(answered)
    }),
  search: async (params: { offset: number; limit: number }) => {
    if (params.offset >= status.hangFrom) return new Promise((_, fail) => status.held.push(fail))
    if (status.hangFrom !== Infinity) {
      const ids = Array.from({ length: params.limit }, (_, at) => 777000100 + params.offset + at)
      return { ids, terms: [], total: 500, narrowed: false }
    }
    return { ids: [777000003, 777000004, 777000005], terms: [], total: 3, narrowed: false }
  },
  dialogueSearch: async () => ({ hits: [], total: 0, reachable: 0, narrowed: false }),
  metaSearch: async () => ({ ids: status.localLate ? [777000001, 777000002] : [], total: status.localLate ? 2 : 0 }),
}))

/// How long `Search.svelte` holds the restore for its statuses.
const STATUS_HOLD_MS = 1500
const OPENED = '#/g/777000004'

const everywhere: SearchState = { ...defaultSearch, scope: 'all', query: 'glasses' }
const tagSearch: SearchState = { ...defaultSearch, scope: 'hitomi', query: 'glasses' }

/// jsdom draws nothing, so every card sits at the top: a mark there is a card
/// that is where it was.
function openedHere(section?: string) {
  const at = { href: OPENED, nth: 0, top: 0, ...(section ? { section } : {}) }
  history.replaceState({ tsuburuPlace: { at, opened: true } }, '')
}

const opened = () => document.querySelector<HTMLElement>(`main a[href="${OPENED}"]`)

/// How long the page settles once the card or the noted offset is placed
/// (`SETTLE_MS` in `place.ts`).
const SETTLE_WINDOW_MS = 3000
const FROM_LOCAL = '#/g/777000002'
const TAG_NEIGHBOUR = '#/g/777000003'

/// Opened from the snapshot section, whose status answers only when the case
/// says, with a tag-section card after it.
function openedFromLocalBesideTag() {
  status.pending = false
  status.localLate = true
  history.replaceState(
    {
      tsuburuPlace: {
        at: { href: FROM_LOCAL, nth: 0, top: 0, section: 'local' },
        after: [{ href: TAG_NEIGHBOUR, nth: 0, top: 300, section: 'hitomi' }],
        before: [{ href: '#/g/777000001', nth: 0, top: -300, section: 'local' }],
        opened: true,
      },
    },
    '',
  )
}

let teardown: (() => void) | undefined

beforeEach(() => {
  vi.useFakeTimers()
  status.pending = true
  status.answer = () => {}
  status.hangFrom = Infinity
  status.localLate = false
  status.answerLocal = () => {}
  forget()
  localStorage.clear()
  history.replaceState(null, '')
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('scrollBy', vi.fn())
})

afterEach(() => {
  teardown?.()
  teardown = undefined
  // Settled before the screen goes, so nothing is left arriving for the next case.
  status.answer()
  status.answerLocal()
  status.held.splice(0).forEach((fail) => fail(new Error('the case is over')))
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
  history.replaceState(null, '')
})

describe('the statuses an everywhere search waits for', () => {
  test('a dialogue status that does not answer holds focus back only for a moment', async () => {
    openedHere('hitomi')
    render(Search, { params: everywhere })
    teardown = keepPlace({ returnFocus: true })
    await vi.advanceTimersByTimeAsync(STATUS_HOLD_MS - 100)
    expect(opened()).not.toBeNull()
    expect(document.activeElement).toBe(document.body)

    await vi.advanceTimersByTimeAsync(200)
    expect(document.activeElement).toBe(opened())
  })

  test('answering late, it does not take the focus already given', async () => {
    openedHere('hitomi')
    render(Search, { params: everywhere })
    teardown = keepPlace({ returnFocus: true })
    await vi.advanceTimersByTimeAsync(STATUS_HOLD_MS + 100)
    const focused = opened()
    expect(document.activeElement).toBe(focused)

    status.answer()
    await vi.advanceTimersByTimeAsync(3100)
    expect(document.activeElement).toBe(focused)
  })

  test('answering in time, focus comes with it and not later', async () => {
    openedHere('hitomi')
    render(Search, { params: everywhere })
    teardown = keepPlace({ returnFocus: true })
    await vi.advanceTimersByTimeAsync(300)
    expect(document.activeElement).toBe(document.body)

    status.answer()
    await vi.advanceTimersByTimeAsync(50)
    expect(document.activeElement).toBe(opened())
  })

  test("a card whose section is still to come: no neighbour from another section takes focus first", async () => {
    openedFromLocalBesideTag()
    render(Search, { params: everywhere })
    teardown = keepPlace({ returnFocus: true })
    await vi.advanceTimersByTimeAsync(STATUS_HOLD_MS + 500)
    expect(document.querySelector(`main a[href="${TAG_NEIGHBOUR}"]`)).not.toBeNull()
    expect(document.activeElement).toBe(document.body)

    status.answerLocal()
    await vi.advanceTimersByTimeAsync(100)
    expect(document.activeElement).toBe(document.querySelector(`main a[href="${FROM_LOCAL}"]`))
  })

  test('its section landing just inside the settle window: the card takes focus, the neighbour never does', async () => {
    openedFromLocalBesideTag()
    render(Search, { params: everywhere })
    teardown = keepPlace({ returnFocus: true })
    await vi.advanceTimersByTimeAsync(STATUS_HOLD_MS + SETTLE_WINDOW_MS - 300)
    expect(document.activeElement).toBe(document.body)

    status.answerLocal()
    await vi.advanceTimersByTimeAsync(100)
    expect(document.activeElement).toBe(document.querySelector(`main a[href="${FROM_LOCAL}"]`))
  })

  test('its section still to come when the settle window ends: the neighbour stands in, as before', async () => {
    openedFromLocalBesideTag()
    render(Search, { params: everywhere })
    teardown = keepPlace({ returnFocus: true })
    await vi.advanceTimersByTimeAsync(STATUS_HOLD_MS + SETTLE_WINDOW_MS + 300)
    const neighbour = document.querySelector<HTMLElement>(`main a[href="${TAG_NEIGHBOUR}"]`)
    expect(document.activeElement).toBe(neighbour)
    expect(scrollBy).toHaveBeenCalled()

    // The restore is over: the section landing later moves nothing.
    status.answerLocal()
    await vi.advanceTimersByTimeAsync(100)
    expect(document.activeElement).toBe(neighbour)
  })

  test('mounted on a tag search, then back to an everywhere search: that entry waits too', async () => {
    const view = render(Search, { params: tagSearch })
    await vi.advanceTimersByTimeAsync(50)
    openedHere('hitomi')
    await view.rerender({ params: everywhere })
    teardown = keepPlace({ returnFocus: true })
    await vi.advanceTimersByTimeAsync(300)
    expect(opened()).not.toBeNull()
    expect(document.activeElement).toBe(document.body)

    await vi.advanceTimersByTimeAsync(STATUS_HOLD_MS)
    expect(document.activeElement).toBe(opened())
  })

  test('mounted on an everywhere search, then back to a tag search: that entry does not wait', async () => {
    const view = render(Search, { params: everywhere })
    await vi.advanceTimersByTimeAsync(50)
    openedHere()
    await view.rerender({ params: tagSearch })
    teardown = keepPlace({ returnFocus: true })
    await vi.advanceTimersByTimeAsync(100)
    expect(document.activeElement).toBe(opened())
  })
})

describe('a reload asking again for every page it had', () => {
  test('still out when the screen goes, it does not hold the next list back', async () => {
    status.pending = false
    status.hangFrom = 100
    history.replaceState({ tsuburuPlace: { count: 150 } }, '')
    const view = render(Search, { params: tagSearch })
    await vi.advanceTimersByTimeAsync(50)
    view.unmount()

    const main = document.body.appendChild(document.createElement('main'))
    main.innerHTML = `<a href="${OPENED}">777000004</a>`
    openedHere()
    teardown = keepPlace({ returnFocus: true })
    expect(document.activeElement).toBe(opened())
    teardown()
    teardown = undefined
    main.remove()
  })

  test('still out when the same screen moves on to an everywhere search, it does not hold that one back', async () => {
    status.pending = false
    status.hangFrom = 100
    history.replaceState({ tsuburuPlace: { count: 150 } }, '')
    const view = render(Search, { params: tagSearch })
    await vi.advanceTimersByTimeAsync(50)

    const first = '#/g/777000100'
    history.replaceState({ tsuburuPlace: { at: { href: first, nth: 0, top: 0, section: 'hitomi' }, opened: true } }, '')
    await view.rerender({ params: everywhere })
    teardown = keepPlace({ returnFocus: true })
    await vi.advanceTimersByTimeAsync(300)
    expect(document.activeElement).toBe(document.querySelector(`main a[href="${first}"]`))
  })
})
