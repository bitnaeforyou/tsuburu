/// Where a list was left, kept on the list's own history entry.
///
/// Back out of a work used to land at the top of a list cut back to its first
/// page, so a reader who had pressed "load more" a few times had to do it all
/// again and scroll down to where they were. Every list screen now notes on
/// its history entry which work was opened, where on the screen that work's
/// card sat and how many works were loaded. Coming back to the entry - the
/// back button, the Android back gesture, a swipe - reads it again; so does a
/// reload, which keeps the entry.
///
/// A history entry, rather than the page's storage or the server: it dies
/// with the tab and its history, so it leaves no new trace of what was read.

export type Place = {
  /// The address of the work that was opened from the list.
  opened?: string
  /// How far from the top of the screen that work's link was when it was.
  top?: number
  /// How far down the page was, for a list left without opening anything.
  scrollY?: number
  /// How many works the list had loaded.
  count?: number
}

const KEY = 'tsuburuPlace'

/// A link to a work, in whichever list is on the screen.
export const WORK_LINK = 'main a[href^="#/g/"]'

/// How far off a card may sit before it is moved back; under this it is
/// rounding, and moving it would be a jump of its own.
const NEAR_ENOUGH_PX = 2

/// When the page is asked again where the opened card is. The cards that are
/// put back from memory are there at the first ask; a list fetched again
/// after a reload arrives later, and covers keep changing heights after it.
const ATTEMPTS_MS = [0, 50, 150, 300, 500, 800, 1200, 2000, 3000]

/// How long a scroll waits before it is written down. Safari refuses more
/// than about a hundred history writes in thirty seconds.
const SCROLL_NOTE_MS = 300

/// Set on the root while a list is put back. The grid skips drawing cards
/// off the screen and counts each at a guessed height until it is drawn,
/// and the cards above the opened one have not been drawn since the list
/// came back: the card landed in the right place on the screen with the
/// page a few hundred pixels shorter or longer above it than the reader
/// left it. Drawing them all while the list is put back gives each its real
/// height, which the grid then remembers.
export const PLACING_CLASS = 'placing'

let warned = false

/// What this history entry says about where its list was left.
export function heldPlace(): Place | null {
  const state: unknown = history.state
  if (!state || typeof state !== 'object' || !(KEY in state)) return null
  const place = (state as Record<string, unknown>)[KEY]
  return place && typeof place === 'object' ? (place as Place) : null
}

/// Adds to what this history entry says about its list. Anything else on the
/// entry's state is kept.
export function notePlace(change: Place) {
  const state: unknown = history.state
  const others = state && typeof state === 'object' ? state : {}
  const place = { ...heldPlace(), ...change }
  try {
    history.replaceState({ ...others, [KEY]: place }, '')
  } catch (cause) {
    // Safari throws once the writes come too fast. The next one gets through,
    // and only the place is lost meanwhile, so it is said once.
    if (!warned) console.warn('where the list was left could not be noted:', cause)
    warned = true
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

/// Whether this entry was left with a place to go back to, so the screen's
/// own scroll keeping stays out of the way.
export function placeHeld(): boolean {
  const place = heldPlace()
  return Boolean(place && (place.opened || (place.scrollY ?? 0) > 0))
}

function linkTo(href: string): HTMLElement | undefined {
  return [...document.querySelectorAll<HTMLElement>(WORK_LINK)].find(
    (link) => link.getAttribute('href') === href,
  )
}

/// Keeps the place of the list on the current history entry and, when the
/// entry already holds one, puts the list back there: the card that was
/// opened back where it sat on the screen, with focus on its link. Returns a
/// teardown, to run when the screen goes.
export function keepPlace(): () => void {
  const want = heldPlace()
  // The list puts itself back after its cards are drawn; the browser trying
  // first, on a page that has no cards yet, is what landed at the top. Set
  // on this entry only: the work opened next gets the browser's own.
  history.scrollRestoration = 'manual'

  let restoring = Boolean(want && (want.opened || (want.scrollY ?? 0) > 0))
  let focused = false
  let frame = 0
  let noteTimer: ReturnType<typeof setTimeout> | undefined
  const timers: ReturnType<typeof setTimeout>[] = []
  const INPUTS = ['wheel', 'touchstart', 'pointerdown', 'keydown'] as const

  const stopRestoring = () => {
    restoring = false
    document.documentElement.classList.remove(PLACING_CLASS)
    timers.forEach(clearTimeout)
    cancelAnimationFrame(frame)
    for (const input of INPUTS) removeEventListener(input, stopRestoring, true)
  }

  const attempt = () => {
    if (!restoring || !want) return
    const link = want.opened ? linkTo(want.opened) : undefined
    if (link) {
      const off = link.getBoundingClientRect().top - (want.top ?? 0)
      if (Math.abs(off) > NEAR_ENOUGH_PX) scrollBy(0, off)
      // Back to the card the reader left from, as if they had never gone.
      // Only from nowhere: a reader who has moved on keeps their focus.
      if (!focused && (document.activeElement === null || document.activeElement === document.body)) {
        link.focus({ preventScroll: true })
      }
      focused = true
      return
    }
    // A work opened from the list that is not in it any more - pushed down
    // by new works on top - leaves the list at its top rather than at a
    // place that now shows something else.
    if (want.opened) return
    const y = want.scrollY ?? 0
    if (Math.abs(window.scrollY - y) > NEAR_ENOUGH_PX) scrollTo(0, y)
  }

  if (restoring) {
    document.documentElement.classList.add(PLACING_CLASS)
    // Whatever the reader does with the page says where they want to be.
    for (const input of INPUTS) addEventListener(input, stopRestoring, { capture: true, passive: true })
    attempt()
    // Before the next paint, after whatever the screen drew this turn.
    frame = requestAnimationFrame(attempt)
    for (const after of ATTEMPTS_MS) timers.push(setTimeout(attempt, after))
    timers.push(setTimeout(stopRestoring, ATTEMPTS_MS[ATTEMPTS_MS.length - 1] + 1))
  }

  // Noted on the way out of the list, before the work's address replaces it:
  // by the time the screen is torn down the entry is the work's.
  const onClick = (event: MouseEvent) => {
    const target = event.target
    if (!(target instanceof Element)) return
    // The star on a card sits inside its link and opens nothing.
    if (target.closest('button')) return
    const link = target.closest<HTMLElement>(WORK_LINK)
    const href = link?.getAttribute('href')
    if (!link || !href) return
    clearTimeout(noteTimer)
    notePlace({ opened: href, top: link.getBoundingClientRect().top, scrollY: window.scrollY })
  }
  document.addEventListener('click', onClick, true)

  // Scrolled by the reader: the place is theirs now, not the work opened
  // before it, so a reload brings back where they scrolled to.
  const onScroll = () => {
    if (restoring) return
    clearTimeout(noteTimer)
    noteTimer = setTimeout(() => {
      notePlace({ opened: undefined, top: undefined, scrollY: Math.max(0, Math.round(window.scrollY)) })
    }, SCROLL_NOTE_MS)
  }
  addEventListener('scroll', onScroll, { passive: true })

  return () => {
    stopRestoring()
    clearTimeout(noteTimer)
    document.removeEventListener('click', onClick, true)
    removeEventListener('scroll', onScroll)
  }
}
