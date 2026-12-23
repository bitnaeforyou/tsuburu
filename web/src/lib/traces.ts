/// What the page keeps between visits about what was looked for: recent
/// searches, the result lists it can put back and where each screen was
/// left.
///
/// Held by the server, in the history file a phone's system backup leaves
/// out, rather than in the page's own storage, which goes into that backup
/// with the settings. The modules that use these read the copy here
/// synchronously, as they once read the page's storage, and every change
/// is sent on in the background.
///
/// Until the server's copy has been read, changes are kept here and sent
/// once it is. A first read that fails or takes too long is tried again on
/// the next change and when the page is shown again. When the server cannot
/// keep these (its history file is unavailable), nothing is sent anywhere:
/// the copy here lasts for the visit and nothing is written to the page's
/// storage instead.

import * as api from './api'

export const held: {
  searches: string[]
  results: unknown[]
  scroll: Record<string, number>
} = { searches: [], results: [], scroll: {} }

/// How long the first screen waits for the server's copy, and for moving
/// what the page kept itself, before it is drawn without them. The server
/// is on this machine, or is the one that just served the page.
const HYDRATE_PATIENCE_MS = 2000

/// `waiting`: not read yet, or the last read failed and is tried again.
/// `live`: read, so changes are sent. `off`: the server cannot keep these.
let state: 'waiting' | 'live' | 'off' = 'waiting'
/// Whether a read is on its way, so a second one is not started.
let reading = false
/// Whether a first read was made and failed, so the next change or showing
/// the page again tries once more.
let failedOnce = false
/// Changes made before the server's copy was read, sent once it is. Keyed
/// so a later change of the same thing replaces the earlier one.
const pending = new Map<string, () => void>()
let searchOps = 0
/// Counts changes made here, so a late answer does not undo a newer one.
let changes = 0
/// Writes go out one after another, so two replacements of the kept
/// results cannot land in the other order.
let queue: Promise<void> = Promise.resolve()
/// Search writes still waiting, so an answer is only taken while no later
/// change of this page's own would be undone by it.
let searchWrites = 0
let warned = false

function take(found: api.Traces) {
  held.searches = found.searches
  held.results = found.results
  held.scroll = Object.fromEntries(found.scroll)
}

/// Takes the server's copy without undoing what was changed here while it
/// was not read yet: those changes are about to be sent.
function takeUnder(found: api.Traces) {
  if (pending.size === 0) {
    take(found)
    return
  }
  const here = { ...held, scroll: { ...held.scroll } }
  take(found)
  const keys = [...pending.keys()]
  if (keys.some((key) => key.startsWith('search:'))) held.searches = here.searches
  if (keys.includes('results')) held.results = here.results
  for (const key of keys) {
    if (!key.startsWith('scroll:')) continue
    const screen = key.slice('scroll:'.length)
    held.scroll[screen] = here.scroll[screen]
  }
}

/// Reads the server's copy, sends what was changed meanwhile and, once
/// those are answered, moves over anything the page still keeps in its own
/// storage from before.
/// Never rejects.
async function connect(signal: AbortSignal): Promise<void> {
  if (reading || state !== 'waiting') return
  reading = true
  try {
    takeUnder(await api.traces(signal))
  } catch (cause) {
    if (cause instanceof api.ApiError && cause.kind === 'storage') {
      state = 'off'
      pending.clear()
      console.warn('recent searches are kept for this visit only:', cause)
    } else {
      if (!failedOnce) console.warn('recent searches are kept here until the server answers:', cause)
      failedOnce = true
    }
    return
  } finally {
    reading = false
  }
  state = 'live'
  const waiting = [...pending.values()]
  pending.clear()
  for (const write of waiting) write()
  // The move's answer replaces what is shown, so it must not be older than
  // these writes: wait until no write is left on its way, then send it.
  let last: Promise<void>
  do {
    last = queue
    await last
  } while (last !== queue)
  await moveOldTraces()
}

/// Tries the read again after a failed one, with its own patience.
function retry() {
  if (!failedOnce || reading || state !== 'waiting') return
  const giveUp = new AbortController()
  const timer = setTimeout(() => giveUp.abort(), HYDRATE_PATIENCE_MS)
  void connect(giveUp.signal).finally(() => clearTimeout(timer))
}

if (typeof document !== 'undefined') {
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') retry()
  })
}

/// Waits at most `HYDRATE_PATIENCE_MS` in all for the server's copy and
/// for moving what the page kept itself; a move still on its way then
/// finishes after the first screen is drawn. Never rejects.
export async function hydrate(): Promise<void> {
  const giveUp = new AbortController()
  let timer: ReturnType<typeof setTimeout> | undefined
  const patience = new Promise<void>((resolve) => {
    timer = setTimeout(() => {
      giveUp.abort()
      resolve()
    }, HYDRATE_PATIENCE_MS)
  })
  try {
    await Promise.race([connect(giveUp.signal), patience])
  } finally {
    clearTimeout(timer)
  }
}

/// Where the page kept these before the server held them.
const OLD_KEYS = ['tsuburu.recent', 'tsuburu.results', 'tsuburu.scroll'] as const

/// The value under `key` in the page's storage: `undefined` when there is
/// none, `null` when there is one that does not read.
function readOld(key: string): unknown {
  const raw = localStorage.getItem(key)
  if (raw === null) return undefined
  try {
    return JSON.parse(raw)
  } catch {
    return null
  }
}

/// The server's bounds (`tsuburu-store`): it leaves out what passes them,
/// so leaving it out here as well keeps the import well inside the
/// server's body limit, which an old, unbounded value could pass. A body
/// refused for its size would be refused again on every load.
const RECENT_SEARCHES_KEPT = 12
const MAX_SEARCH_BYTES = 1024
const MAX_KEPT_RESULTS_BYTES = 1024 * 1024
const SCROLL_PLACES_KEPT = 200
const MAX_SCROLL_KEY_BYTES = 1024

const bytesOf = (text: string) => new TextEncoder().encode(text).length

/// What the page's storage still holds from before, in the shape the
/// server takes; a value that does not read, or that passes the server's
/// bounds, is left out. `null` when it holds none of the keys.
function oldTraces(): Partial<api.Traces> | null {
  const [searches, results, scroll] = OLD_KEYS.map(readOld)
  if ([searches, results, scroll].every((value) => value === undefined)) return null
  const old: Partial<api.Traces> = {}
  if (Array.isArray(searches)) {
    old.searches = searches
      .filter((row): row is string => typeof row === 'string' && bytesOf(row) <= MAX_SEARCH_BYTES)
      .slice(0, RECENT_SEARCHES_KEPT)
  }
  if (Array.isArray(results) && bytesOf(JSON.stringify(results)) <= MAX_KEPT_RESULTS_BYTES) {
    old.results = results
  }
  if (scroll && typeof scroll === 'object' && !Array.isArray(scroll)) {
    old.scroll = Object.entries(scroll)
      .filter(
        (place): place is [string, number] =>
          Number.isFinite(place[1]) && bytesOf(place[0]) <= MAX_SCROLL_KEY_BYTES,
      )
      .slice(-SCROLL_PLACES_KEPT)
  }
  return old
}

/// Copies what the page kept in its own storage before 0.6.20 to the
/// server, once. The keys are removed only after the server has answered
/// that the copy is written; anything else leaves them for the next load,
/// and taking the same traces in twice changes nothing.
async function moveOldTraces() {
  try {
    const old = oldTraces()
    if (!old) return
    const before = changes
    const kept = await api.takeInTraces(old)
    for (const key of OLD_KEYS) localStorage.removeItem(key)
    // A change made while this was on its way is newer than the answer.
    if (changes === before) take(kept)
  } catch (cause) {
    console.warn('recent searches kept in this browser are moved on a later visit:', cause)
  }
}

function warnOnce(cause: unknown) {
  if (warned) return
  warned = true
  console.warn('a recent search or scroll place was not saved:', cause)
}

/// Runs `dispatch`, which queues a write, once the server's copy is read;
/// until then keeps it under `key`, replacing an earlier change of the same
/// thing.
function send(key: string, dispatch: () => void) {
  changes++
  if (state === 'off') return
  if (state === 'live') {
    dispatch()
    return
  }
  pending.delete(key)
  pending.set(key, dispatch)
  retry()
}

function enqueue(write: () => Promise<unknown>) {
  queue = queue.then(write).then(
    () => undefined,
    (cause) => warnOnce(cause),
  )
}

function sendSearches(write: () => Promise<{ searches: string[] }>) {
  send(`search:${searchOps++}`, () => {
    searchWrites++
    enqueue(async () => {
      try {
        const { searches } = await write()
        // Another window may have searched too; its searches show from here.
        if (searchWrites === 1) held.searches = searches
      } finally {
        searchWrites--
      }
    })
  })
}

export function rememberSearch(query: string) {
  sendSearches(() => api.rememberSearch(query))
}

export function forgetSearches(query?: string) {
  sendSearches(() => api.forgetSearches(query))
}

export function keepResults(rows: unknown[]) {
  held.results = rows
  send('results', () => enqueue(() => api.keepResults(rows)))
}

export function markScroll(key: string, y: number) {
  // iOS reports a negative offset while the list is pulled past its top.
  const offset = Math.max(0, Math.round(y))
  held.scroll[key] = offset
  send(`scroll:${key}`, () => enqueue(() => api.markScroll(key, offset)))
}

/// Adds recent searches from a backup to the server's, and shows the
/// result. Rejects when the server cannot keep them.
export async function takeIn(old: Partial<api.Traces>): Promise<void> {
  take(await api.takeInTraces(old))
}

/// Resolves once every change sent so far has been answered. For tests.
export function settled(): Promise<void> {
  return queue
}
