/// The pages of a list by name - an artist's works, a series - kept in this
/// tab, so going back to one shows what was loaded without asking again.
///
/// Held in memory only: it goes with the tab. A reload starts without it and
/// asks again for as many works as the history entry says were loaded.

import type { ArtistResponse } from './api'

/// A list as far as it was loaded. `offset` is how far into the server's list
/// that went, which repeats dropped from `ids` can put ahead of its length.
export type Listing = { info: ArtistResponse; ids: number[]; offset: number }

/// How many lists are kept. Enough to go from an artist to a work, on to its
/// series and back again.
const KEEP = 6

/// How long a list is put back as it was. hitomi is posted to all day; a list
/// older than this is asked again, from its first page.
const KEPT_FOR_MS = 3 * 60 * 60 * 1000

/// The most works the server gives in one answer (`MAX_LIMIT`).
export const MOST_PER_REQUEST = 100

const kept = new Map<string, Listing & { foundAt: number }>()

export function recallListing(key: string): Listing | null {
  const found = kept.get(key)
  if (!found) return null
  if (Date.now() - found.foundAt >= KEPT_FOR_MS) {
    kept.delete(key)
    return null
  }
  // Asked for again, so it is not the next one out.
  kept.delete(key)
  kept.set(key, found)
  return { info: found.info, ids: found.ids, offset: found.offset }
}

/// Keeps what the list has loaded. Another page of the same list keeps the
/// time its first page was found.
export function keepListing(key: string, listing: Listing) {
  const foundAt = kept.get(key)?.foundAt ?? Date.now()
  kept.delete(key)
  kept.set(key, { ...listing, foundAt })
  while (kept.size > KEEP) {
    const oldest = kept.keys().next().value
    if (oldest === undefined) break
    kept.delete(oldest)
  }
}

export function forgetListings() {
  kept.clear()
}

/// What a refill got: the works joined so far, how far into the server's list
/// it asked, and why it stopped early, when it did.
export type Filled = Listing & { failure?: unknown }

/// Asks for the first `count` works of a list, as few answers as the server
/// allows, and joins them, going on from `from` when a refill that failed
/// partway is tried again. Stops early when the list turns out shorter.
///
/// A failure after the first answer keeps what had come and says why it
/// stopped, so the reader keeps those works and a retry asks only for the
/// rest. A failure before anything came is thrown.
export async function fillTo(
  count: number,
  page: (from: number, limit: number) => Promise<ArtistResponse>,
  from?: Listing,
): Promise<Filled> {
  let info = from?.info ?? null
  const ids = [...(from?.ids ?? [])]
  // Where the next answer starts in the server's list. Not `ids.length`:
  // repeats are dropped from `ids`, and asking from there again would skip
  // a work when the list moved up between answers.
  let offset = from?.offset ?? 0
  const seen = new Set(ids)
  while (ids.length < count && (info === null || offset < info.total)) {
    let next: ArtistResponse
    try {
      next = await page(offset, Math.min(count - ids.length, MOST_PER_REQUEST))
    } catch (failure) {
      if (info === null) throw failure
      return { info, ids, offset, failure }
    }
    info = next
    offset += next.ids.length
    const before = ids.length
    // The list can move between answers; a work listed twice would stop a
    // keyed list from drawing.
    for (const id of next.ids) {
      if (seen.has(id)) continue
      seen.add(id)
      ids.push(id)
    }
    if (ids.length === before) break
  }
  if (info === null) throw new Error('a list was refilled to no works')
  return { info, ids, offset }
}
