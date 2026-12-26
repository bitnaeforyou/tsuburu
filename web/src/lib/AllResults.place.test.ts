/// Back from a work to the search across every source: its sections are
/// asked again and answer one by one, and the card that was opened gets its
/// place and focus back only once its own section is there.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { render } from '@testing-library/svelte'
import { defaultSearch } from './router'
import { keepPlace, listArriving } from './place'
import AllResults from './AllResults.svelte'

type Answer = { ids: number[]; terms: never[]; total: number; narrowed: boolean }

const answers = vi.hoisted(() => ({
  titles: (): Promise<{ ids: number[]; total: number }> => Promise.reject(new Error('unset')),
  tags: (): Promise<Answer> => Promise.reject(new Error('unset')),
  tagSearches: 0,
}))

vi.mock('./Card.svelte', async () => await import('../testing/CardStub.svelte'))
vi.mock('./DialogueHitList.svelte', () => ({ default: () => {} }))
vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  metaSearch: () => answers.titles(),
  search: () => {
    answers.tagSearches++
    return answers.tags()
  },
  dialogueSearch: async () => ({ hits: [], total: 0, reachable: 0, narrowed: false }),
}))

const TITLES = [777000001, 777000002, 777000003, 777000004]
const TAGS = [777000003, 777000004, 777000005, 777000006]
const answered = (ids: number[]): Answer => ({ ids, terms: [], total: ids.length, narrowed: false })
const titled = (ids: number[]) => async () => ({ ids, total: ids.length })

/// An answer the case hands out when it wants to.
function later<T>() {
  let settle!: (value: T) => void
  let fail!: (cause: unknown) => void
  const promise = new Promise<T>((resolve, reject) => {
    settle = resolve
    fail = reject
  })
  return { promise, settle, fail }
}

const params = { ...defaultSearch, scope: 'all' as const, query: 'glasses' }

function screen(available: { localAvailable: boolean; dialogueAvailable: boolean }) {
  const main = document.body.appendChild(document.createElement('main'))
  return render(AllResults, { target: main, props: { params, order: 'default', ...available } })
}

const both = { localAvailable: true, dialogueAvailable: false }
/// What the search screen passes before its statuses have answered.
const unknown = { localAvailable: false, dialogueAvailable: false }

const copies = (id: number) => [...document.querySelectorAll<HTMLElement>(`main a[href="#/g/${id}"]`)]

/// Long enough for every answer handed out to be drawn and acted on.
const drawn = () => vi.advanceTimersByTimeAsync(40)

/// jsdom follows a clicked link to its fragment a moment later.
const stayOnList = (event: Event) => event.preventDefault()

/// How far down the page was when the work was opened. jsdom draws nothing,
/// so every card sits at the top and only this tells the places apart.
const SCROLLED = 500

function scrolled(y: number) {
  Object.defineProperty(window, 'scrollY', { configurable: true, value: y })
}

/// Opens `id` from the tag section, where it is listed after the snapshot's copy.
async function openedFromTags(id: number) {
  answers.titles = titled(TITLES)
  answers.tags = async () => answered(TAGS)
  const view = screen(both)
  await drawn()
  expect(copies(777000006)).toHaveLength(1)
  scrolled(SCROLLED)
  const keeping = keepPlace({ returnFocus: true })
  const listed = copies(id)
  listed[listed.length - 1].click()
  keeping()
  scrolled(0)
  view.unmount()
  document.body.innerHTML = ''
  answers.tagSearches = 0
}

let teardown: (() => void) | undefined

beforeEach(() => {
  vi.useFakeTimers()
  document.addEventListener('click', stayOnList)
  history.replaceState(null, '')
  answers.tagSearches = 0
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('scrollBy', vi.fn())
})

afterEach(() => {
  document.removeEventListener('click', stayOnList)
  teardown?.()
  teardown = undefined
  vi.useRealTimers()
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('coming back to the search across every source', () => {
  test("waits for the opened card's own section, and focuses the copy it was opened from", async () => {
    await openedFromTags(777000004)
    const tags = later<Answer>()
    answers.tags = () => tags.promise
    screen(both)
    teardown = keepPlace({ returnFocus: true })
    // The snapshot answers first, with its own copy of the work.
    await drawn()
    expect(copies(777000004)).toHaveLength(1)
    expect(document.activeElement).toBe(document.body)
    expect(scrollTo).not.toHaveBeenCalled()

    tags.settle(answered(TAGS))
    await drawn()
    expect(document.activeElement).toBe(copies(777000004)[1])
  })

  test('a failed section counts as answered, so the rest is put back', async () => {
    await openedFromTags(777000005)
    const tags = later<Answer>()
    answers.tags = () => tags.promise
    screen(both)
    teardown = keepPlace({ returnFocus: true })
    await drawn()
    expect(copies(777000001)).toHaveLength(1)
    expect(scrollTo).not.toHaveBeenCalled()
    // The opened card's section fails: none of its cards will come.
    tags.fail(new Error('offline'))
    await drawn()
    expect(scrollTo).toHaveBeenCalledWith(0, SCROLLED)
    expect(document.activeElement).toBe(document.body)
  })
})

describe('a status answering after the cards', () => {
  test('adds its own section and leaves the drawn ones be, so hitomi is asked once', async () => {
    await openedFromTags(777000004)
    const titles = later<{ ids: number[]; total: number }>()
    answers.titles = () => titles.promise
    const view = screen(unknown)
    teardown = keepPlace({ returnFocus: true })
    // The search screen holds the restore until its statuses have answered.
    const statuses = listArriving()
    await drawn()
    const tagCopy = copies(777000004)[0]
    expect(tagCopy).toBeDefined()

    await view.rerender({ localAvailable: true })
    statuses.arrived()
    await drawn()
    // The snapshot's section is asked; nothing is decided while it is out.
    expect(document.activeElement).toBe(document.body)
    titles.settle({ ids: TITLES, total: TITLES.length })
    await drawn()
    expect(copies(777000004)).toEqual([expect.anything(), tagCopy])
    expect(document.activeElement).toBe(tagCopy)
    expect(answers.tagSearches).toBe(1)
  })

  test('after focus was put back keeps the focused card on the page, and focus on it', async () => {
    await openedFromTags(777000006)
    const view = screen(unknown)
    teardown = keepPlace({ returnFocus: true })
    await drawn()
    const focused = copies(777000006)[0]
    expect(document.activeElement).toBe(focused)

    await view.rerender({ localAvailable: true })
    await drawn()
    expect(copies(777000001)).toHaveLength(1)
    expect(focused.isConnected).toBe(true)
    expect(document.activeElement).toBe(focused)

    await view.rerender({ dialogueAvailable: true })
    await drawn()
    expect(document.activeElement).toBe(focused)
    expect(answers.tagSearches).toBe(1)
  })

  test('the screen left while a section is out says nothing settled to the page going', async () => {
    await openedFromTags(777000006)
    const tags = later<Answer>()
    answers.tags = () => tags.promise
    const view = screen(both)
    const keeping = keepPlace({ returnFocus: true })
    await drawn()
    view.unmount()
    expect(scrollTo).not.toHaveBeenCalled()
    expect(scrollBy).not.toHaveBeenCalled()
    expect(document.activeElement).toBe(document.body)
    keeping()
  })
})
