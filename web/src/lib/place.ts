/// Where a list was left, kept on the list's own history entry.
///
/// Back out of a work used to land at the top of a list cut back to its first
/// page, so a reader who had pressed "load more" a few times had to do it all
/// again and scroll down to where they were. Every list screen now notes on
/// its history entry which card the place is kept by, the cards beside it,
/// where on the screen they sat and how many works were loaded. Coming back
/// to the entry - the back button, the Android back gesture, a swipe - reads
/// it again; so does a reload, which keeps the entry.
///
/// A history entry, rather than the page's storage or the server: it goes
/// with the tab and its history, and stays out of the browser's global
/// history and of any address shared or bookmarked. It is not gone the
/// moment the tab is: a browser that restores its last session, or reopens a
/// closed tab, writes the entry's state to disk and brings it back.

/// One card on the screen: which link, which of the links with that address
/// (a work can be listed twice on one screen, once per source), and how far
/// from the top of the screen it sat. On a screen of sections, also which
/// section it was in: once a section fails, the count of copies before it
/// no longer tells the copies apart.
export type Mark = { href: string; nth: number; top: number; section?: string }

export type Place = {
  /// The card the place is kept by: the work that was opened, or the first
  /// card on the screen when the list was left by scrolling.
  at?: Mark
  /// The cards that followed it and came before it, nearest first. They say
  /// whether `at` is still where it was, and stand in for it when it is not:
  /// a work read moves to the top of History, an un-starred one leaves
  /// Favorites, and the reader comes back to where they were, not to it.
  after?: Mark[]
  before?: Mark[]
  /// Whether `at` was opened, so focus goes back to the list on return.
  opened?: boolean
  /// How far down the page was, for when none of those cards is listed any more.
  scrollY?: number
  /// How many works the list had loaded.
  count?: number
}

const KEY = 'tsuburuPlace'
const VIEW_KEY = 'tsuburuView'

/// A link to a work, in whichever list is on the screen.
export const WORK_LINK = 'main a[href^="#/g/"]'

/// How many cards on each side are noted beside the one the place is kept by.
const NEIGHBOURS = 2

/// How far off a card may sit before it is moved back; under this it is
/// rounding, and moving it would be a jump of its own.
const NEAR_ENOUGH_PX = 2

/// When the page is asked again where the card is, counted from the first
/// time it is found: covers keep changing the heights above it after that.
const SETTLE_MS = [0, 50, 150, 300, 500, 800, 1200, 2000, 3000]

/// How long a list may take to arrive before the restore gives up. A reload
/// asks again for every page that was loaded, one answer after another, and
/// on a slow phone connection that is seconds.
const WAIT_MS = 15_000

/// How long a scroll waits before it is written down. Safari refuses more
/// than about a hundred history writes in thirty seconds.
const SCROLL_NOTE_MS = 300

/// Set on the root while a list is put back. The grid skips drawing cards
/// off the screen and counts each at a guessed height until it is drawn,
/// and the cards above the one put back have not been drawn since the list
/// came back: it landed in the right place on the screen with the page a
/// few hundred pixels shorter or longer above it than the reader left it.
/// Drawing them all while the list is put back gives each its real height,
/// which the grid then remembers.
export const PLACING_CLASS = 'placing'

const INPUTS = ['wheel', 'touchstart', 'pointerdown', 'keydown'] as const

/// Names the section of a screen a card is listed in (`AllResults.svelte`).
const SECTION_ATTRIBUTE = 'data-list-section'

let warned = false

function asMark(value: unknown): Mark | undefined {
  if (!value || typeof value !== 'object') return undefined
  const { href, nth, top } = value as Record<string, unknown>
  if (typeof href !== 'string' || typeof nth !== 'number' || typeof top !== 'number') return undefined
  const { section } = value as Record<string, unknown>
  return typeof section === 'string' ? { href, nth, top, section } : { href, nth, top }
}

function asMarks(value: unknown): Mark[] {
  return Array.isArray(value) ? value.map(asMark).filter((mark) => mark !== undefined) : []
}

/// What this history entry says about where its list was left.
export function heldPlace(): Place | null {
  const state: unknown = history.state
  if (!state || typeof state !== 'object' || !(KEY in state)) return null
  const held = (state as Record<string, unknown>)[KEY]
  if (!held || typeof held !== 'object') return null
  const { at, after, before, opened, scrollY, count } = held as Record<string, unknown>
  return {
    at: asMark(at),
    after: asMarks(after),
    before: asMarks(before),
    opened: opened === true,
    scrollY: typeof scrollY === 'number' ? scrollY : undefined,
    count: typeof count === 'number' ? count : undefined,
  }
}

/// Writes over this history entry's state with `change` added to it.
function noteOnEntry(change: Record<string, unknown>) {
  const state: unknown = history.state
  const others = state && typeof state === 'object' ? state : {}
  try {
    history.replaceState({ ...others, ...change }, '')
  } catch (cause) {
    // Safari throws once the writes come too fast, until its thirty-second
    // window ends. The write is not tried again, so the entry stays as last
    // noted until the next note, and it is said once.
    if (!warned) console.warn('where the list was left could not be noted:', cause)
    warned = true
  }
}

/// Adds to what this history entry says about its list. Anything else on the
/// entry's state is kept.
export function notePlace(change: Place) {
  noteOnEntry({ [KEY]: { ...heldPlace(), ...change } })
}

/// How a screen of the reader's own works was showing its list on this
/// entry: which shelf, in which order, found by what. Each screen reads its
/// own fields and treats anything else as its default; an entry noted before
/// views were kept has none.
export type View = Record<string, unknown>

/// What this history entry says about how its list was shown.
export function heldView(): View {
  const state: unknown = history.state
  if (!state || typeof state !== 'object' || !(VIEW_KEY in state)) return {}
  const held = (state as Record<string, unknown>)[VIEW_KEY]
  return held && typeof held === 'object' && !Array.isArray(held) ? { ...held } : {}
}

/// Notes a change in how the list is shown, in the same write that forgets
/// which card the place was kept by: those were the cards of the list shown
/// before, and the place they keep is not in this one.
function noteView(change: View) {
  const place = heldPlace()
  noteOnEntry({
    [VIEW_KEY]: { ...heldView(), ...change },
    ...(place && { [KEY]: { ...place, at: undefined, after: undefined, before: undefined, opened: false } }),
  })
}

/// How the screen that calls this, as it opens, notes a change in how its
/// list is shown. Once the address is no longer the screen's, the change is
/// not noted: between a card's click and the screen going, the entry that is
/// current is the work's, and an answer landing then is not the work's view.
export function viewNotesHere(): (change: View) => void {
  const address = location.href
  return (change) => {
    if (location.href === address) noteView(change)
  }
}

/// How many works the list on this entry had loaded, when it says.
export function heldCount(): number {
  const count = heldPlace()?.count
  return typeof count === 'number' && Number.isInteger(count) && count > 0 ? count : 0
}

/// Notes how many works the list has loaded, so a reload asks for as many.
export function noteCount(count: number) {
  if (heldPlace()?.count === count) return
  notePlace({ count })
}

/// Forgets which card the place was kept by, for a list replaced by another
/// on the same entry (another language picked on an artist's screen).
export function forgetCards() {
  notePlace({ at: undefined, after: undefined, before: undefined, opened: false })
}

/// Whether this entry was left with a card to go back to, so the screen's own
/// scroll keeping stays out of the way.
export function placeHeld(): boolean {
  return Boolean(heldPlace()?.at)
}

let arriving = 0
const settledLists = new Set<() => void>()

/// What a screen says back about a list it said was arriving.
export type Arrival = {
  /// It is all there: answered or failed, and drawn.
  arrived: () => void
  /// The screen went before it was: nothing is left to put back, and the
  /// page on its way out is not one to scroll or focus.
  left: () => void
}

/// Says that the list on the screen is still arriving: a reload asking again
/// for every page it had, or the sections of the search across every source,
/// each answering on its own. Until it has arrived, a card that is not there
/// yet is waited for rather than given up on, and one that is there is not
/// taken for the place while the rest may still land around it.
export function listArriving(): Arrival {
  arriving++
  let done = false
  const end = () => {
    if (done) return false
    done = true
    arriving--
    return arriving === 0
  }
  return {
    arrived: () => {
      if (end()) settledLists.forEach((settled) => settled())
    },
    left: () => void end(),
  }
}

let undecided = 0

/// Says that which sections the screen has is not known yet: a section may
/// still be added to it. Until the returned call, a card whose section has
/// no card on the page is not stood in for by a neighbour from another
/// section, which would take focus only to hand it on when the section
/// lands. The list is not held for it: the card is placed, and focused,
/// once its section is there. When the page has settled and the section has
/// still not come, the neighbour stands in after all.
export function sectionsUndecided(): () => void {
  undecided++
  let done = false
  return () => {
    if (done) return
    done = true
    undecided--
  }
}

/// The links a card can be found and focused by. A dialogue row has a second
/// link on its cover, kept out of the tab order and hidden from screen
/// readers; landing focus there would announce nothing.
function workLinks(): HTMLElement[] {
  return [...document.querySelectorAll<HTMLElement>(WORK_LINK)].filter(
    (link) =>
      link.tabIndex >= 0 &&
      !link.closest('[aria-hidden="true"], [hidden], [inert]') &&
      Boolean(link.textContent?.trim() || link.getAttribute('aria-label')),
  )
}

function sectionOf(link: HTMLElement): string | undefined {
  return link.closest(`[${SECTION_ATTRIBUTE}]`)?.getAttribute(SECTION_ATTRIBUTE) ?? undefined
}

function markOf(links: HTMLElement[], index: number): Mark {
  const href = links[index].getAttribute('href') ?? ''
  const nth = links.slice(0, index).filter((link) => link.getAttribute('href') === href).length
  const mark = { href, nth, top: links[index].getBoundingClientRect().top }
  const section = sectionOf(links[index])
  return section === undefined ? mark : { ...mark, section }
}

/// The card at `index` and the cards beside it, as a place to come back to.
function around(links: HTMLElement[], index: number): Pick<Place, 'at' | 'after' | 'before'> {
  const after: Mark[] = []
  const before: Mark[] = []
  for (let step = 1; step <= NEIGHBOURS; step++) {
    if (index + step < links.length) after.push(markOf(links, index + step))
    if (index - step >= 0) before.push(markOf(links, index - step))
  }
  return { at: markOf(links, index), after, before }
}

function indexOf(links: HTMLElement[], mark: Mark): number {
  // A section lists a work once, so the section alone names the copy.
  if (mark.section !== undefined) {
    return links.findIndex((link) => link.getAttribute('href') === mark.href && sectionOf(link) === mark.section)
  }
  const same = links.flatMap((link, index) => (link.getAttribute('href') === mark.href ? [index] : []))
  // Only the copy it was: another copy of the work sits in another section,
  // among other cards, and the one it was may be in a section still to come.
  return same[mark.nth] ?? -1
}

/// Not `findLastIndex`, which Android WebView before 97 does not have.
function lastCopy(links: HTMLElement[], mark: Mark): number {
  for (let index = links.length - 1; index >= 0; index--) {
    if (links[index].getAttribute('href') === mark.href) return index
  }
  return -1
}

/// Whether the card at `index` still has a neighbour it had, so the reader
/// coming back to it sees what they saw around it.
function staysPut(links: HTMLElement[], index: number, want: Place): boolean {
  const next = want.after?.[0]
  const previous = want.before?.[0]
  if (!next && !previous) return true
  return (
    (next !== undefined && links[index + 1]?.getAttribute('href') === next.href) ||
    (previous !== undefined && links[index - 1]?.getAttribute('href') === previous.href)
  )
}

type AnchorOptions = {
  /// Whether a neighbour from another section may stand in for a card whose
  /// section is still to come: only once the restore can wait no longer.
  lastResort: boolean
}

/// Which card on the screen to put back, and where: the one the place was
/// kept by while it sits where it did, else the nearest neighbour still listed.
function anchorFor(
  links: HTMLElement[],
  want: Place,
  { lastResort }: AnchorOptions,
): { link: HTMLElement; mark: Mark } | null {
  if (!want.at) return null
  const at = indexOf(links, want.at)
  if (at >= 0 && staysPut(links, at, want)) return { link: links[at], mark: want.at }
  // Once the list is all there, a section that failed or no longer lists the
  // work leaves fewer copies of it than it was opened among. The last one,
  // among the cards it sat between, is the copy it was. A mark that names its
  // section needs no guess: that section no longer lists it.
  const last = arriving === 0 && at < 0 && want.at.section === undefined ? lastCopy(links, want.at) : -1
  if (last >= 0 && staysPut(links, last, want)) return { link: links[last], mark: want.at }
  // A neighbour stands in only once the list is all there: before that, the
  // card it stands in for may be the part still to come.
  if (arriving > 0) return null
  const after = want.after ?? []
  const before = want.before ?? []
  const section = want.at.section
  const sectionToCome =
    !lastResort && undecided > 0 && section !== undefined && !links.some((link) => sectionOf(link) === section)
  for (let step = 0; step < Math.max(after.length, before.length); step++) {
    for (const mark of [after[step], before[step]]) {
      if (!mark || (sectionToCome && mark.section !== section)) continue
      const found = indexOf(links, mark)
      if (found >= 0) return { link: links[found], mark }
    }
  }
  return null
}

/// The link a click opened, among the ones a card is focused by: the cover
/// of a dialogue row is not one, and the row's own link follows it.
function clickedIndex(links: HTMLElement[], clicked: HTMLElement): number {
  const direct = links.indexOf(clicked)
  if (direct >= 0) return direct
  const href = clicked.getAttribute('href')
  const same = links.flatMap((link, index) => (link.getAttribute('href') === href ? [index] : []))
  const following = same.find(
    (index) => clicked.compareDocumentPosition(links[index]) & Node.DOCUMENT_POSITION_FOLLOWING,
  )
  return following ?? same[same.length - 1] ?? -1
}

export type KeepPlaceOptions = {
  /// Whether to put focus back on the card. Only on the way back to a list:
  /// after a reload, a focus ring would show for a touch reader and a screen
  /// reader would start reading in the middle of the list.
  returnFocus: boolean
}

/// Keeps the place of the list on the current history entry and, when the
/// entry already holds one, puts the list back there: the card back where it
/// sat on the screen and, on the way back, focus on its link. Returns a
/// teardown, to run when the screen goes.
export function keepPlace({ returnFocus }: KeepPlaceOptions): () => void {
  const want = heldPlace()
  // The list puts itself back after its cards are drawn; the browser trying
  // first, on a page that has no cards yet, is what landed at the top. The
  // mode belongs to the entry that is current, and a new entry copies it, so
  // the work's screen sets it back (`App.svelte`).
  history.scrollRestoration = 'manual'

  let restoring = Boolean(want?.at)
  // A scroll is the reader's only once they have done something; until then
  // it is this restore's own, or the page settling under covers.
  let moved = !restoring
  let decided = false
  let settling = false
  /// Whether this restore has moved the page yet. Until it has, nothing but
  /// the reader takes the page off the top: dragging a scrollbar, a screen
  /// reader's own scroll and the like send no input to see. A scroll that
  /// moved nothing, asked for at the top of a page too short for it, does
  /// not count.
  let scrolledOwn = false
  let lastY = window.scrollY
  /// The link focus was put on, so a later answer that takes it off the page
  /// does not leave focus nowhere.
  let focused: HTMLElement | undefined
  let frame = 0
  let noteTimer: ReturnType<typeof setTimeout> | undefined
  let observer: MutationObserver | undefined
  const timers: ReturnType<typeof setTimeout>[] = []

  const stopRestoring = () => {
    restoring = false
    document.documentElement.classList.remove(PLACING_CLASS)
    timers.forEach(clearTimeout)
    cancelAnimationFrame(frame)
    observer?.disconnect()
    settledLists.delete(onSettled)
  }

  const settle = () => {
    if (settling) return
    settling = true
    timers.forEach(clearTimeout)
    for (const after of SETTLE_MS) timers.push(setTimeout(attempt, after))
    timers.push(setTimeout(endSettling, SETTLE_MS[SETTLE_MS.length - 1] + 1))
  }

  // A card whose section has still not come is given up on: its neighbour
  // from another section stands in, as it would once the sections are known,
  // rather than the reader being left on the noted offset with no focus.
  function endSettling() {
    attempt({ lastResort: true })
    stopRestoring()
  }

  // More came after the page had started to settle: it settles again round
  // whatever that moved.
  function onSettled() {
    settling = false
    attempt()
  }

  const nowhere = () => document.activeElement === null || document.activeElement === document.body

  /// Back to the card the reader left from, as if they had never gone; to
  /// its neighbour, quietly, when it has moved. Only from nowhere: a reader
  /// who has moved on keeps their focus.
  function focusCard(link: HTMLElement) {
    if (!returnFocus || !want?.opened) {
      decided = true
      return
    }
    if (!decided) {
      decided = true
      if (!nowhere()) return
      link.focus({ preventScroll: true })
      focused = link
      return
    }
    // Focus follows the card when the link it was put on is gone, or is
    // still where the reader's focus is but no longer the card.
    if (!focused || link === focused) return
    if (document.activeElement === focused || (!focused.isConnected && nowhere())) {
      link.focus({ preventScroll: true })
      focused = link
    }
  }

  function scrollOwn(scroll: () => void) {
    const before = window.scrollY
    scroll()
    if (window.scrollY !== before) scrolledOwn = true
  }

  function attempt({ lastResort }: AnchorOptions = { lastResort: false }) {
    if (!restoring || !want) return
    const links = workLinks()
    const anchor = anchorFor(links, want, { lastResort })
    if (anchor) {
      const off = anchor.link.getBoundingClientRect().top - anchor.mark.top
      if (Math.abs(off) > NEAR_ENOUGH_PX) scrollOwn(() => scrollBy(0, off))
      // What is still to come may land around the card, or be the copy of
      // it that was opened: focus and the settling wait for all of it.
      if (arriving > 0) return
      focusCard(anchor.link)
      settle()
      return
    }
    // Not there yet, or the rest of the list is still on its way.
    if (links.length === 0 || arriving > 0) return
    // None of the cards is listed any more: where the page was. Focus is
    // still the card's to take if it turns up while the page settles.
    const y = want.scrollY ?? 0
    if (Math.abs(window.scrollY - y) > NEAR_ENOUGH_PX) scrollOwn(() => scrollTo(0, y))
    settle()
  }

  // One attempt per frame, however many changes the page saw in it.
  const nextFrame = () => {
    if (frame) return
    frame = requestAnimationFrame(() => {
      frame = 0
      attempt()
    })
  }

  const onInput = () => {
    moved = true
    // Whatever the reader does with the page says where they want to be.
    if (restoring) stopRestoring()
  }
  for (const input of INPUTS) addEventListener(input, onInput, { capture: true, passive: true })

  if (restoring) {
    document.documentElement.classList.add(PLACING_CLASS)
    // The list arrives when it arrives; every change to the page is a chance
    // that the card is there now.
    observer = new MutationObserver(nextFrame)
    observer.observe(document.body, { childList: true, subtree: true })
    settledLists.add(onSettled)
    attempt()
    // Before the next paint, after whatever the screen drew this turn.
    nextFrame()
    if (!settling) timers.push(setTimeout(stopRestoring, WAIT_MS))
  }

  // Noted on the way out of the list, before the work's address replaces it:
  // by the time the screen is torn down the entry is the work's.
  const onClick = (event: MouseEvent) => {
    // A new tab or window leaves the reader on this list.
    if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
    const target = event.target
    if (!(target instanceof Element)) return
    // The star on a card sits inside its link and opens nothing.
    if (target.closest('button')) return
    const clicked = target.closest<HTMLElement>(WORK_LINK)
    if (!clicked) return
    const links = workLinks()
    const index = clickedIndex(links, clicked)
    if (index < 0) return
    clearTimeout(noteTimer)
    notePlace({ ...around(links, index), opened: true, scrollY: window.scrollY })
  }
  document.addEventListener('click', onClick, true)

  // Scrolled by the reader: the place is theirs now, not the work opened
  // before it, so a reload brings back where they scrolled to - by the first
  // card on the screen, which still holds when the cards above it come back
  // at other heights.
  const noteScroll = () => {
    const links = workLinks()
    const first = links.findIndex((link) => link.getBoundingClientRect().bottom > 0)
    const cards = first >= 0 ? around(links, first) : { at: undefined, after: undefined, before: undefined }
    notePlace({ ...cards, opened: false, scrollY: Math.max(0, Math.round(window.scrollY)) })
  }
  const onScroll = () => {
    const y = window.scrollY
    const leftTop = lastY <= NEAR_ENOUGH_PX && y > NEAR_ENOUGH_PX
    lastY = y
    // Off the top before the restore has moved the page is the reader. Not
    // any change: a page drawn shorter than the work's screen it replaced
    // pulls its scroll up, never down, and a page at the top is not shifted
    // by what lands above it.
    if (restoring && !scrolledOwn && leftTop) onInput()
    if (restoring || !moved) return
    clearTimeout(noteTimer)
    noteTimer = setTimeout(noteScroll, SCROLL_NOTE_MS)
  }
  addEventListener('scroll', onScroll, { passive: true })

  return () => {
    stopRestoring()
    clearTimeout(noteTimer)
    for (const input of INPUTS) removeEventListener(input, onInput, true)
    document.removeEventListener('click', onClick, true)
    removeEventListener('scroll', onScroll)
  }
}
