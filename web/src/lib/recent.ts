/// Searches lately made, so one made before is one keystroke away.
///
/// Held by the server with the reading history (see `traces.ts`), not in
/// the page's own storage: a phone copies that storage into its system
/// backup, and what somebody looked for is reading history too.

import { forgetSearches, held, rememberSearch } from './traces'

const KEEP = 12

export function recent(): string[] {
  return held.searches
}

export function remember(query: string) {
  const asked = query.trim()
  if (!asked) return
  held.searches = [asked, ...held.searches.filter((row) => row !== asked)].slice(0, KEEP)
  rememberSearch(asked)
}

export function forget(query?: string) {
  held.searches = query === undefined ? [] : held.searches.filter((row) => row !== query)
  forgetSearches(query)
}
