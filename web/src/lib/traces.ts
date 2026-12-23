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
/// Until `hydrate` has read the server's copy, or when the server cannot
/// keep these (its history file is unavailable), nothing is sent anywhere:
/// the copy here lasts for the visit and nothing is written to the page's
/// storage instead.

import * as api from './api'

export const held: {
  searches: string[]
  results: unknown[]
  scroll: Record<string, number>
} = { searches: [], results: [], scroll: {} }

/// How long the first screen waits for the server's copy before it is
/// drawn without it. The server is on this machine, or is the one that
/// just served the page.
const HYDRATE_PATIENCE_MS = 2000

/// Whether the server's copy was read, so changes are worth sending.
let live = false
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

/// Runs `body` with a signal that gives up after `HYDRATE_PATIENCE_MS`.
async function patiently<T>(body: (signal: AbortSignal) => Promise<T>): Promise<T> {
  const giveUp = new AbortController()
  const timer = setTimeout(() => giveUp.abort(), HYDRATE_PATIENCE_MS)
  try {
    return await body(giveUp.signal)
  } finally {
    clearTimeout(timer)
  }
}

/// Reads the server's copy, then moves over anything the page still keeps
/// in its own storage from before. Never rejects: without the server's
/// copy, the visit keeps these in memory only.
export async function hydrate(): Promise<void> {
  try {
    take(await patiently(api.traces))
    live = true
  } catch (cause) {
    console.warn('recent searches are kept for this visit only:', cause)
    return
  }
  await moveOldTraces()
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

/// What the page's storage still holds from before, in the shape the
/// server takes; a value that does not read is left out. `null` when it
/// holds none of the keys.
function oldTraces(): Partial<api.Traces> | null {
  const [searches, results, scroll] = OLD_KEYS.map(readOld)
  if ([searches, results, scroll].every((value) => value === undefined)) return null
  const old: Partial<api.Traces> = {}
  if (Array.isArray(searches)) {
    old.searches = searches.filter((row): row is string => typeof row === 'string')
  }
  if (Array.isArray(results)) old.results = results
  if (scroll && typeof scroll === 'object' && !Array.isArray(scroll)) {
    old.scroll = Object.entries(scroll).filter(
      (place): place is [string, number] => Number.isFinite(place[1]),
    )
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
    const kept = await patiently((signal) => api.takeInTraces(old, signal))
    for (const key of OLD_KEYS) localStorage.removeItem(key)
    take(kept)
  } catch (cause) {
    console.warn('recent searches kept in this browser are moved on a later visit:', cause)
  }
}

function warnOnce(cause: unknown) {
  if (warned) return
  warned = true
  console.warn('a recent search or scroll place was not saved:', cause)
}

function send(write: () => Promise<unknown>) {
  if (!live) return
  queue = queue.then(write).then(
    () => undefined,
    (cause) => warnOnce(cause),
  )
}

function sendSearches(write: () => Promise<{ searches: string[] }>) {
  if (!live) return
  searchWrites++
  send(async () => {
    try {
      const { searches } = await write()
      // Another window may have searched too; its searches show from here.
      if (searchWrites === 1) held.searches = searches
    } finally {
      searchWrites--
    }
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
  send(() => api.keepResults(rows))
}

export function markScroll(key: string, y: number) {
  held.scroll[key] = y
  send(() => api.markScroll(key, y))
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
