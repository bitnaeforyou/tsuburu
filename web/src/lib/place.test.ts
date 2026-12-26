/// Going back from a work to the list it was opened from puts the list back
/// where the reader left it: the card that was opened where it sat on the
/// screen and focus on its link, or, when that card has moved or gone, the
/// card beside it. The place lives on the history entry.

import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import {
  forgetCards,
  heldCount,
  heldPlace,
  heldView,
  keepPlace,
  listArriving,
  noteCount,
  notePlace,
  viewNotesHere,
  placeHeld,
  type Place,
} from './place'

const HEIGHT = 300

/// Lays the rows of `html` out one under another, `HEIGHT` tall, from the
/// current scroll; every link in a row sits at the row's top.
function layout(html: string) {
  document.body.innerHTML = `<main>${html}</main>`
  const rows = [...document.querySelectorAll<HTMLElement>('main > *')]
  rows.forEach((row, at) => {
    for (const link of row.querySelectorAll<HTMLElement>('a')) {
      link.getBoundingClientRect = () =>
        ({ top: at * HEIGHT - window.scrollY, bottom: (at + 1) * HEIGHT - window.scrollY }) as DOMRect
    }
  })
}

/// A grid list of works, one card per id.
function list(ids: number[]) {
  layout(ids.map((id) => `<article><a href="#/g/${id}"><button>star</button>${id}</a></article>`).join(''))
  return [...document.querySelectorAll<HTMLAnchorElement>('main a')]
}

const range = (from: number, count: number) => Array.from({ length: count }, (_, at) => from + at)
const card = (id: number) => document.querySelector<HTMLElement>(`main a[href="#/g/${id}"]`)!

function scrolled(y: number) {
  Object.defineProperty(window, 'scrollY', { configurable: true, value: y })
}

/// What clicking card `id` notes, as a reader at `scrollY` would leave it.
function leftAt(ids: number[], id: number, y: number): Place {
  list(ids)
  scrolled(y)
  const keeping = keepPlace({ returnFocus: true })
  card(id).click()
  keeping()
  document.body.innerHTML = ''
  scrolled(0)
  return heldPlace()!
}

let teardown: (() => void) | undefined

/// jsdom follows a clicked link to its fragment a moment later, which would
/// make a new history entry under the test.
const stayOnList = (event: Event) => event.preventDefault()

beforeEach(() => {
  document.addEventListener('click', stayOnList)
  vi.useFakeTimers()
  history.replaceState(null, '')
  history.scrollRestoration = 'auto'
  scrolled(0)
  vi.stubGlobal('scrollBy', vi.fn((_x: number, dy: number) => scrolled(window.scrollY + dy)))
  vi.stubGlobal('scrollTo', vi.fn((_x: number, y: number) => scrolled(y)))
})

afterEach(() => {
  document.removeEventListener('click', stayOnList)
  teardown?.()
  teardown = undefined
  vi.useRealTimers()
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('the loaded page count', () => {
  test('is kept on the history entry, which a reload keeps', () => {
    noteCount(75)
    expect(heldCount()).toBe(75)
    expect(history.state).toEqual({ tsuburuPlace: { count: 75 } })
  })

  test('keeps whatever else the entry holds', () => {
    history.replaceState({ other: 1 }, '')
    noteCount(50)
    expect(history.state).toEqual({ other: 1, tsuburuPlace: { count: 50 } })
  })

  test('is none on a new entry, or one holding nonsense', () => {
    expect(heldCount()).toBe(0)
    history.replaceState({ tsuburuPlace: { count: 'lots', at: { href: 1 } } }, '')
    expect(heldCount()).toBe(0)
    expect(placeHeld()).toBe(false)
  })
})

describe('how the list is shown', () => {
  const noteView = (change: Record<string, unknown>) => viewNotesHere()(change)

  test('is none on a new entry, or on one noted before views were kept', () => {
    expect(heldView()).toEqual({})
    history.replaceState({ tsuburuPlace: { count: 50 } }, '')
    expect(heldView()).toEqual({})
    history.replaceState({ tsuburuView: ['shelf'] }, '')
    expect(heldView()).toEqual({})
  })

  test('is added to on the entry, keeping whatever else it holds', () => {
    history.replaceState({ other: 1 }, '')
    noteView({ shelf: 'A' })
    noteView({ order: 'title' })
    expect(heldView()).toEqual({ shelf: 'A', order: 'title' })
    expect(history.state.other).toBe(1)
  })

  test('changing forgets the card the place was kept by, in the same write', () => {
    list(range(777000001, 5))
    scrolled(250)
    const keeping = keepPlace({ returnFocus: true })
    card(777000003).click()
    keeping()
    noteCount(5)
    const replacing = vi.spyOn(history, 'replaceState')
    noteView({ shelf: 'A' })
    expect(replacing).toHaveBeenCalledTimes(1)
    expect(placeHeld()).toBe(false)
    expect(heldPlace()).toMatchObject({ opened: false, scrollY: 250, count: 5 })
  })

  test('on an entry with no place, makes none', () => {
    noteView({ order: 'pages' })
    expect(history.state).toEqual({ tsuburuView: { order: 'pages' } })
  })

  test("is not noted once the address is no longer the screen's", () => {
    const listAddress = location.href
    const note = viewNotesHere()
    // A card clicked: the work's entry is current before the list is gone.
    history.pushState(null, '', '#/g/777000003')
    note({ find: 'glasses' })
    expect(history.state).toBeNull()
    history.replaceState(null, '', listAddress)
  })
})

describe('opening a work', () => {
  test('notes the card, the cards beside it and where they sat on the screen', () => {
    const links = list(range(777000001, 5))
    scrolled(250)
    teardown = keepPlace({ returnFocus: true })
    links[2].click()
    expect(heldPlace()).toMatchObject({
      at: { href: '#/g/777000003', nth: 0, top: 350 },
      after: [
        { href: '#/g/777000004', top: 650 },
        { href: '#/g/777000005', top: 950 },
      ],
      before: [
        { href: '#/g/777000002', top: 50 },
        { href: '#/g/777000001', top: -250 },
      ],
      opened: true,
      scrollY: 250,
    })
  })

  test('the star inside a card opens nothing, and notes nothing', () => {
    list([777000001])
    teardown = keepPlace({ returnFocus: true })
    document.querySelector('button')!.click()
    expect(heldPlace()).toBeNull()
  })

  test('a work opened in a new tab or window leaves the reader here, and notes nothing', () => {
    const links = list([777000001, 777000002])
    teardown = keepPlace({ returnFocus: true })
    for (const modifier of ['ctrlKey', 'metaKey', 'shiftKey'] as const) {
      links[1].dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, [modifier]: true }))
    }
    links[1].dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, button: 1 }))
    expect(heldPlace()).toBeNull()
  })

  test("a dialogue row's cover notes the row's own link, the one focus can land on", () => {
    layout(
      range(777000001, 3)
        .map(
          (id) =>
            `<li><a class="thumb" href="#/g/${id}?p=4" tabindex="-1" aria-hidden="true"></a>` +
            `<a class="body" href="#/g/${id}?p=4">${id}</a></li>`,
        )
        .join(''),
    )
    teardown = keepPlace({ returnFocus: true })
    document.querySelectorAll<HTMLElement>('a.thumb')[1].click()
    expect(heldPlace()).toMatchObject({
      at: { href: '#/g/777000002?p=4', nth: 0, top: 300 },
      after: [{ href: '#/g/777000003?p=4' }],
      before: [{ href: '#/g/777000001?p=4' }],
    })
  })
})

describe('scrolling the list', () => {
  test('makes the place the first card on the screen, not the work opened before', () => {
    const links = list(range(777000001, 6))
    teardown = keepPlace({ returnFocus: true })
    links[1].click()
    dispatchEvent(new Event('wheel'))
    scrolled(700)
    dispatchEvent(new Event('scroll'))
    vi.advanceTimersByTime(400)
    // 777000003 runs from 600 to 900: the first card still on the screen.
    expect(heldPlace()).toMatchObject({
      at: { href: '#/g/777000003', top: -100 },
      after: [{ href: '#/g/777000004' }, { href: '#/g/777000005' }],
      opened: false,
      scrollY: 700,
    })
    expect(placeHeld()).toBe(true)
  })

  test("the restore's own scrolling, and the page settling after it, change nothing", () => {
    const place = leftAt(range(777000001, 75), 777000040, 11600)
    list(range(777000001, 75))
    teardown = keepPlace({ returnFocus: true })
    vi.advanceTimersByTime(3100)
    // A cover arriving moves the page after the restore has stopped.
    scrolled(window.scrollY + 40)
    dispatchEvent(new Event('scroll'))
    vi.advanceTimersByTime(400)
    expect(heldPlace()).toEqual(place)
  })
})

describe('coming back', () => {
  test('puts the opened card back where it sat, and focus on its link', () => {
    const place = leftAt(range(777000001, 75), 777000040, 11580)
    expect(place.at?.top).toBe(120)
    const links = list(range(777000001, 75))
    teardown = keepPlace({ returnFocus: true })
    // Card 40 is the 40th, 300px apart: its top is 11700 down the page.
    expect(window.scrollY).toBe(11700 - 120)
    expect(document.activeElement).toBe(links[39])
    expect(history.scrollRestoration).toBe('manual')
  })

  test('after a reload, puts the card back but leaves focus where it is', () => {
    leftAt(range(777000001, 75), 777000040, 11580)
    list(range(777000001, 75))
    teardown = keepPlace({ returnFocus: false })
    expect(window.scrollY).toBe(11580)
    expect(document.activeElement).toBe(document.body)
  })

  test('focuses without scrolling, so the focus is no jump of its own', () => {
    leftAt([777000001, 777000002], 777000002, 0)
    const links = list([777000001, 777000002])
    const focus = vi.spyOn(links[1], 'focus')
    teardown = keepPlace({ returnFocus: true })
    expect(focus).toHaveBeenCalledWith({ preventScroll: true })
  })

  test('waits for a list that arrives later', async () => {
    leftAt(range(777000001, 3), 777000003, 550)
    teardown = keepPlace({ returnFocus: true })
    // Fetched again, the list comes frames after the screen does.
    await vi.advanceTimersByTimeAsync(400)
    expect(scrollBy).not.toHaveBeenCalled()
    list(range(777000001, 3))
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(550)
    expect(document.activeElement).toBe(card(777000003))
  })

  test('waits for a slow refill well past a few seconds, then puts the card back', async () => {
    leftAt(range(777000001, 300), 777000250, 74700)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    // The first answer is on the screen; the card is in the third.
    list(range(777000001, 100))
    await vi.advanceTimersByTimeAsync(4000)
    list(range(777000001, 200))
    await vi.advanceTimersByTimeAsync(4000)
    expect(scrollTo).not.toHaveBeenCalled()
    list(range(777000001, 300))
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(74700)
    expect(document.activeElement).toBe(card(777000250))
  })

  test('gives up on a list that never comes, and stops drawing every card', async () => {
    leftAt(range(777000001, 3), 777000003, 550)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    await vi.advanceTimersByTimeAsync(15_100)
    expect(document.documentElement).not.toHaveClass('placing')
    list(range(777000001, 3))
    await vi.advanceTimersByTimeAsync(100)
    expect(scrollBy).not.toHaveBeenCalled()
    arrived()
  })

  test('keeps the card in place as the page around it settles', () => {
    leftAt(range(777000001, 3), 777000003, 550)
    list(range(777000001, 3))
    teardown = keepPlace({ returnFocus: true })
    expect(window.scrollY).toBe(550)
    // Covers above it arrive and every card grows.
    for (const [at, link] of [...document.querySelectorAll<HTMLElement>('main a')].entries()) {
      link.getBoundingClientRect = () => ({ top: at * 400 - window.scrollY, bottom: 0 }) as DOMRect
    }
    vi.advanceTimersByTime(300)
    expect(window.scrollY).toBe(750)
  })

  test('leaves the page to the reader once they move it', () => {
    leftAt(range(777000001, 3), 777000003, 550)
    teardown = keepPlace({ returnFocus: true })
    dispatchEvent(new Event('touchstart'))
    list(range(777000001, 3))
    vi.advanceTimersByTime(3000)
    expect(scrollBy).not.toHaveBeenCalled()
  })

  test('does not take focus from something the reader already focused', () => {
    leftAt([777000001, 777000002], 777000002, 0)
    list([777000001, 777000002])
    const box = document.createElement('input')
    document.body.append(box)
    box.focus()
    teardown = keepPlace({ returnFocus: true })
    expect(document.activeElement).toBe(box)
  })

  test('a dialogue row gets focus on its own link, not the hidden cover', () => {
    const rows = range(777000001, 5)
      .map(
        (id) =>
          `<li><a class="thumb" href="#/g/${id}?p=0" tabindex="-1" aria-hidden="true"></a>` +
          `<a class="body" href="#/g/${id}?p=0">${id}</a></li>`,
      )
      .join('')
    layout(rows)
    scrolled(900)
    const keeping = keepPlace({ returnFocus: true })
    document.querySelectorAll<HTMLElement>('a.body')[3].click()
    keeping()
    scrolled(0)
    layout(rows)
    teardown = keepPlace({ returnFocus: true })
    expect(document.activeElement).toBe(document.querySelectorAll('a.body')[3])
    expect(window.scrollY).toBe(900)
  })

  test('the same work in two sections goes back to the one it was opened from', () => {
    // The everywhere search: a section of the snapshot, then hitomi's.
    const sections = `${range(777000001, 4)
      .map((id) => `<article><a href="#/g/${id}">${id}</a></article>`)
      .join('')}${range(777000003, 4)
      .map((id) => `<article><a href="#/g/${id}">${id}</a></article>`)
      .join('')}`
    layout(sections)
    scrolled(1200)
    const keeping = keepPlace({ returnFocus: true })
    const second = document.querySelectorAll<HTMLElement>('main a[href="#/g/777000004"]')[1]
    second.click()
    keeping()
    expect(heldPlace()?.at).toMatchObject({ href: '#/g/777000004', nth: 1 })
    scrolled(0)
    layout(sections)
    teardown = keepPlace({ returnFocus: true })
    expect(window.scrollY).toBe(1200)
    expect(document.activeElement).toBe(document.querySelectorAll('main a[href="#/g/777000004"]')[1])
  })
})

/// The search across every source: the snapshot's section, then hitomi's,
/// each four cards, the same two works in both. Each section answers on its own.
const SNAPSHOT = range(777000001, 4)
const HITOMI = range(777000003, 4)
const sections = (...lists: number[][]) =>
  layout(lists.flat().map((id) => `<article><a href="#/g/${id}">${id}</a></article>`).join(''))
const copies = (id: number) => [...document.querySelectorAll<HTMLElement>(`main a[href="#/g/${id}"]`)]

/// Opens the copy of `id` in hitomi's section, at `y`.
function leftFromHitomi(id: number, y: number) {
  sections(SNAPSHOT, HITOMI)
  scrolled(y)
  const keeping = keepPlace({ returnFocus: true })
  const listed = copies(id)
  listed[listed.length - 1].click()
  keeping()
  document.body.innerHTML = ''
  scrolled(0)
}

describe('sections that answer apart', () => {
  test('the opened card\'s section a frame after the others: no jump, and focus on it', async () => {
    leftFromHitomi(777000006, 1500)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    sections(SNAPSHOT)
    await vi.advanceTimersByTimeAsync(20)
    expect(scrollTo).not.toHaveBeenCalled()
    expect(document.activeElement).toBe(document.body)
    sections(SNAPSHOT, HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(1500)
    expect(document.activeElement).toBe(card(777000006))
  })

  test('the opened card\'s section seconds after the others', async () => {
    leftFromHitomi(777000006, 1500)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    sections(SNAPSHOT)
    await vi.advanceTimersByTimeAsync(4000)
    expect(scrollTo).not.toHaveBeenCalled()
    sections(SNAPSHOT, HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(1500)
    expect(document.activeElement).toBe(card(777000006))
    // And it stays put while the page settles.
    await vi.advanceTimersByTimeAsync(3100)
    expect(window.scrollY).toBe(1500)
  })

  test('a work in both sections, opened from the second: the first copy is not taken for it', async () => {
    leftFromHitomi(777000004, 1200)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    sections(SNAPSHOT)
    await vi.advanceTimersByTimeAsync(4000)
    expect(document.activeElement).toBe(document.body)
    expect(scrollBy).not.toHaveBeenCalled()
    sections(SNAPSHOT, HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(1200)
    expect(document.activeElement).toBe(copies(777000004)[1])
  })

  test('a section above the card that answers last still lands the card where it sat', async () => {
    leftFromHitomi(777000006, 1500)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    sections(HITOMI)
    await vi.advanceTimersByTimeAsync(20)
    // Its only copy so far, between the cards it sat between: put where it
    // sat, but focus waits for the rest, which may hold the copy opened.
    expect(card(777000006).getBoundingClientRect().top).toBe(7 * 300 - 1500)
    expect(document.activeElement).toBe(document.body)
    await vi.advanceTimersByTimeAsync(4000)
    sections(SNAPSHOT, HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(1500)
    expect(document.activeElement).toBe(card(777000006))
  })

  test('a work in both sections, opened from the first, the second answering first: focus on the first', async () => {
    sections(SNAPSHOT, HITOMI)
    scrolled(600)
    const keeping = keepPlace({ returnFocus: true })
    copies(777000004)[0].click()
    keeping()
    document.body.innerHTML = ''
    scrolled(0)
    expect(heldPlace()?.at).toMatchObject({ href: '#/g/777000004', nth: 0 })

    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    // Hitomi's copy sits beside the same work it did in the snapshot.
    sections(HITOMI)
    await vi.advanceTimersByTimeAsync(4000)
    expect(document.activeElement).toBe(document.body)
    sections(SNAPSHOT, HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(document.activeElement).toBe(copies(777000004)[0])
    expect(copies(777000004)[0].getBoundingClientRect().top).toBe(3 * 300 - 600)
  })

  test('opened from its second copy, the section with the first gone: the copy left is the card', async () => {
    leftFromHitomi(777000004, 1200)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    // The snapshot's section failed; hitomi's lists the work once.
    sections(HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(document.activeElement).toBe(card(777000004))
    expect(scrollTo).not.toHaveBeenCalled()
    expect(card(777000004).getBoundingClientRect().top).toBe(5 * 300 - 1200)
  })

  test('the screen left while a section is on its way: the page going is neither scrolled nor focused', async () => {
    leftFromHitomi(777000006, 1500)
    teardown = keepPlace({ returnFocus: true })
    const { left } = listArriving()
    sections(SNAPSHOT)
    await vi.advanceTimersByTimeAsync(20)
    left()
    expect(scrollTo).not.toHaveBeenCalled()
    expect(scrollBy).not.toHaveBeenCalled()
    expect(document.activeElement).toBe(document.body)
  })

  test('more arriving after the page began to settle: it settles again round it', async () => {
    leftFromHitomi(777000006, 1500)
    sections(SNAPSHOT, HITOMI)
    teardown = keepPlace({ returnFocus: true })
    expect(window.scrollY).toBe(1500)
    await vi.advanceTimersByTimeAsync(2000)
    const { arrived } = listArriving()
    await vi.advanceTimersByTimeAsync(900)
    arrived()
    // Past the first settling's end, a section lands above everything.
    await vi.advanceTimersByTimeAsync(1500)
    sections([777000009, 777000010], SNAPSHOT, HITOMI)
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(1500 + 600)
  })

  test('the opened card\'s section fails: where the page was, focus left alone', async () => {
    leftFromHitomi(777000006, 1500)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    sections(SNAPSHOT)
    await vi.advanceTimersByTimeAsync(20)
    expect(scrollTo).not.toHaveBeenCalled()
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(1500)
    expect(document.activeElement).toBe(document.body)
  })

  test('another section fails: the opened card is still put back and focused', async () => {
    leftFromHitomi(777000006, 1500)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    sections(HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    // On the screen where it sat, on a page 1200px shorter above it.
    expect(card(777000006).getBoundingClientRect().top).toBe(7 * 300 - 1500)
    expect(window.scrollY).toBe(1500 - 1200)
    expect(document.activeElement).toBe(card(777000006))
  })
})

describe('the reader, while the list is on its way', () => {
  test('taking the page off the top, with no input to see, keeps it there', async () => {
    leftFromHitomi(777000006, 1500)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    sections(SNAPSHOT)
    await vi.advanceTimersByTimeAsync(20)
    // A scrollbar dragged, or a screen reader scrolling to what it reads.
    scrolled(400)
    dispatchEvent(new Event('scroll'))
    sections(SNAPSHOT, HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(3100)
    expect(window.scrollY).toBe(400)
    expect(scrollBy).not.toHaveBeenCalled()
    expect(document.activeElement).toBe(document.body)
    expect(document.documentElement).not.toHaveClass('placing')
  })

  test('the page pulled up as it is drawn shorter is not the reader', async () => {
    leftFromHitomi(777000006, 1500)
    // Left below where the list's first screen reaches.
    scrolled(2400)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    scrolled(300)
    dispatchEvent(new Event('scroll'))
    sections(SNAPSHOT, HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(1500)
    expect(document.activeElement).toBe(card(777000006))
  })

  test("the restore's own scroll does not count as the reader's", async () => {
    leftFromHitomi(777000006, 1500)
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    sections(HITOMI)
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(300)
    dispatchEvent(new Event('scroll'))
    sections(SNAPSHOT, HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(window.scrollY).toBe(1500)
    expect(document.activeElement).toBe(card(777000006))
  })
})

describe('a scroll the restore asked for that moved nothing', () => {
  test('does not hide the reader taking the page off the top', async () => {
    leftFromHitomi(777000006, 1500)
    // At the top of a page too short for it, the scroll goes nowhere.
    vi.stubGlobal('scrollBy', vi.fn())
    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    sections(HITOMI)
    await vi.advanceTimersByTimeAsync(20)
    expect(scrollBy).toHaveBeenCalled()
    expect(window.scrollY).toBe(0)
    // The reader drags the scrollbar while the snapshot is on its way.
    scrolled(400)
    dispatchEvent(new Event('scroll'))
    const asked = vi.mocked(scrollBy).mock.calls.length
    sections(SNAPSHOT, HITOMI)
    arrived()
    await vi.advanceTimersByTimeAsync(3100)
    expect(scrollBy).toHaveBeenCalledTimes(asked)
    expect(document.activeElement).toBe(document.body)
  })
})

describe('the same work in three sections', () => {
  const DIALOGUE = [777000004, 777000020]
  const inSections = (...lists: [string, number[]][]) =>
    layout(
      lists
        .flatMap(([section, ids]) =>
          ids.map((id) => `<article data-list-section="${section}"><a href="#/g/${id}">${id}</a></article>`),
        )
        .join(''),
    )

  test('opened from the middle copy, the first section failing: focus on the copy it was', async () => {
    inSections(['dialogue', DIALOGUE], ['local', SNAPSHOT], ['hitomi', HITOMI])
    scrolled(1200)
    const keeping = keepPlace({ returnFocus: true })
    copies(777000004)[1].click()
    keeping()
    expect(heldPlace()?.at).toMatchObject({ href: '#/g/777000004', nth: 1, section: 'local' })
    document.body.innerHTML = ''
    scrolled(0)

    teardown = keepPlace({ returnFocus: true })
    const { arrived } = listArriving()
    // The dialogue section failed. Counted by copies, the second is hitomi's
    // now, and it sits after a 777000003 as the snapshot's copy did.
    inSections(['local', SNAPSHOT], ['hitomi', HITOMI])
    arrived()
    await vi.advanceTimersByTimeAsync(20)
    expect(document.activeElement).toBe(copies(777000004)[0])
  })

  test('a place noted before sections were named is still found by its count', async () => {
    notePlace({ at: { href: '#/g/777000004', nth: 1, top: 0 }, opened: true })
    teardown = keepPlace({ returnFocus: true })
    inSections(['local', SNAPSHOT], ['hitomi', HITOMI])
    await vi.advanceTimersByTimeAsync(20)
    expect(document.activeElement).toBe(copies(777000004)[1])
  })
})

describe('focus once given', () => {
  test('follows the card when the link it was on is drawn again', async () => {
    leftFromHitomi(777000006, 1500)
    sections(SNAPSHOT, HITOMI)
    teardown = keepPlace({ returnFocus: true })
    const first = card(777000006)
    expect(document.activeElement).toBe(first)
    // The list is drawn again while the page settles; the old link is gone.
    sections(SNAPSHOT, HITOMI)
    await vi.advanceTimersByTimeAsync(60)
    expect(card(777000006)).not.toBe(first)
    expect(document.activeElement).toBe(card(777000006))
  })

  test('stays where the reader took it', async () => {
    leftFromHitomi(777000006, 1500)
    sections(SNAPSHOT, HITOMI)
    teardown = keepPlace({ returnFocus: true })
    const box = document.body.appendChild(document.createElement('input'))
    box.focus()
    sections(SNAPSHOT, HITOMI)
    document.body.append(box)
    box.focus()
    await vi.advanceTimersByTimeAsync(60)
    expect(document.activeElement).toBe(box)
  })
})

describe('a list that changed while the work was open', () => {
  test('History: the work read moves to the top, and the reader comes back to where they were', () => {
    const before = range(777000001, 60)
    leftAt(before, 777000040, 11580)
    // Reading it stamped it, so it is listed first now.
    const after = [777000040, ...before.filter((id) => id !== 777000040)]
    list(after)
    teardown = keepPlace({ returnFocus: true })
    // The card that followed it is back where it sat: 300px under where the
    // opened card was, with the neighbours above it the reader saw.
    expect(card(777000041).getBoundingClientRect().top).toBe(120 + 300)
    expect(window.scrollY).toBe(11580)
    // Focus does not go to the top of the list, where the work is now.
    expect(document.activeElement).toBe(card(777000041))
  })

  test('Favorites: an un-starred work has left, and its neighbour keeps the place', () => {
    const before = range(777000001, 30)
    leftAt(before, 777000020, 5600)
    list(before.filter((id) => id !== 777000020))
    teardown = keepPlace({ returnFocus: true })
    expect(card(777000021).getBoundingClientRect().top).toBe(5700 + 300 - 5600)
    expect(document.activeElement).toBe(card(777000021))
  })

  test('new works on top push the list down, and the opened card is still found', () => {
    leftAt(range(777000001, 40), 777000030, 8600)
    list([777000901, 777000902, ...range(777000001, 40)])
    teardown = keepPlace({ returnFocus: true })
    expect(card(777000030).getBoundingClientRect().top).toBe(8700 - 8600)
    expect(window.scrollY).toBe(8600 + 600)
    expect(document.activeElement).toBe(card(777000030))
  })

  test('a deleted neighbour does not make the opened card look moved', () => {
    leftAt(range(777000001, 40), 777000030, 8600)
    list(range(777000001, 40).filter((id) => id !== 777000031))
    teardown = keepPlace({ returnFocus: true })
    expect(document.activeElement).toBe(card(777000030))
    expect(window.scrollY).toBe(8600)
  })

  test('with none of its cards listed any more, goes back to where the page was', () => {
    leftAt(range(777000001, 40), 777000030, 8600)
    list(range(777000101, 40))
    teardown = keepPlace({ returnFocus: true })
    expect(window.scrollY).toBe(8600)
    expect(document.activeElement).toBe(document.body)
  })

  test('another list on the same entry forgets the cards of the one before', () => {
    leftAt(range(777000001, 40), 777000030, 8600)
    forgetCards()
    expect(placeHeld()).toBe(false)
  })
})

describe('while a list is put back', () => {
  test('every card is drawn, and only then', () => {
    leftAt([777000001, 777000002], 777000002, 0)
    list([777000001, 777000002])
    teardown = keepPlace({ returnFocus: true })
    expect(document.documentElement).toHaveClass('placing')
    vi.advanceTimersByTime(3100)
    expect(document.documentElement).not.toHaveClass('placing')
  })

  test('drawing them all stops as soon as the reader moves the page', () => {
    leftAt([777000001, 777000002], 777000002, 0)
    list([777000001, 777000002])
    teardown = keepPlace({ returnFocus: true })
    dispatchEvent(new Event('wheel'))
    expect(document.documentElement).not.toHaveClass('placing')
  })

  test('a new entry is not scrolled at all', () => {
    list([777000001])
    teardown = keepPlace({ returnFocus: true })
    vi.advanceTimersByTime(3000)
    expect(scrollTo).not.toHaveBeenCalled()
    expect(scrollBy).not.toHaveBeenCalled()
    expect(document.documentElement).not.toHaveClass('placing')
  })
})
