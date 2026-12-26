/// Back from a work to the search across every source: its sections are
/// asked again and answer one by one, and the card that was opened gets its
/// place and focus back only once its own section is there.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { render, waitFor } from '@testing-library/svelte'
import { defaultSearch } from './router'
import { keepPlace } from './place'
import AllResults from './AllResults.svelte'

type Answer = { ids: number[]; terms: never[]; total: number; narrowed: boolean }

const answers = vi.hoisted(() => ({
  titles: [] as number[],
  tags: (): Promise<Answer> => Promise.reject(new Error('unset')),
}))

vi.mock('./Card.svelte', async () => await import('../testing/CardStub.svelte'))
vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  metaSearch: async () => ({ ids: answers.titles, total: answers.titles.length }),
  search: () => answers.tags(),
}))

const TITLES = [777000001, 777000002, 777000003, 777000004]
const TAGS = [777000003, 777000004, 777000005, 777000006]
const answered = (ids: number[]): Answer => ({ ids, terms: [], total: ids.length, narrowed: false })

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

function screen() {
  const main = document.body.appendChild(document.createElement('main'))
  return render(AllResults, {
    target: main,
    props: { params, order: 'default', localAvailable: true, dialogueAvailable: false },
  })
}

const copies = (id: number) => [...document.querySelectorAll<HTMLElement>(`main a[href="#/g/${id}"]`)]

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
  answers.titles = TITLES
  answers.tags = async () => answered(TAGS)
  const view = screen()
  await waitFor(() => expect(copies(777000006)).toHaveLength(1))
  scrolled(SCROLLED)
  const keeping = keepPlace({ returnFocus: true })
  const listed = copies(id)
  listed[listed.length - 1].click()
  keeping()
  scrolled(0)
  view.unmount()
  document.body.innerHTML = ''
}

let teardown: (() => void) | undefined

beforeEach(() => {
  document.addEventListener('click', stayOnList)
  history.replaceState(null, '')
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('scrollBy', vi.fn())
})

afterEach(() => {
  document.removeEventListener('click', stayOnList)
  teardown?.()
  teardown = undefined
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('coming back to the search across every source', () => {
  test('waits for the opened card\'s own section, and focuses the copy it was opened from', async () => {
    await openedFromTags(777000004)
    const tags = later<Answer>()
    answers.tags = () => tags.promise
    screen()
    teardown = keepPlace({ returnFocus: true })
    // The snapshot answers first, with its own copy of the work.
    await waitFor(() => expect(copies(777000004)).toHaveLength(1))
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(document.activeElement).toBe(document.body)
    expect(scrollTo).not.toHaveBeenCalled()

    tags.settle(answered(TAGS))
    await waitFor(() => expect(document.activeElement).toBe(copies(777000004)[1]))
  })

  test('a failed section counts as answered, so the rest is put back', async () => {
    await openedFromTags(777000005)
    const tags = later<Answer>()
    answers.tags = () => tags.promise
    screen()
    teardown = keepPlace({ returnFocus: true })
    await waitFor(() => expect(copies(777000001)).toHaveLength(1))
    expect(scrollTo).not.toHaveBeenCalled()
    // The opened card's section fails: none of its cards will come.
    tags.fail(new Error('offline'))
    await waitFor(() => expect(scrollTo).toHaveBeenCalledWith(0, SCROLLED))
    expect(document.activeElement).toBe(document.body)
  })
})
