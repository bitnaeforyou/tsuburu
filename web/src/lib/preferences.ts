// What the reader has said they want to see, kept between launches.
//
// The language and the kind live in the address so a link carries them, which
// also meant they were gone the next time the program opened - and a reader
// who only reads Korean had to say so again every time. A link that names
// them still wins; one that does not now means "what I usually read".

import { keep, kept } from './kept'
import { startingLocale, type Locale } from './locale'

const STORED = 'tsuburu.search'

/**
 * How tag and dialogue results are listed: the source's own order (newest
 * added, or best match), or by gallery number from the smallest up.
 */
export type Order = 'default' | 'asc'

const ORDERS: Order[] = ['default', 'asc']

export function isOrder(value: unknown): value is Order {
  return (ORDERS as unknown[]).includes(value)
}

type Stored = { language: string; kind: string; order: Order }

/// The works a first launch shows, by interface language. Most of hitomi is
/// Japanese and Chinese, so a Korean reader who never picked a filter would
/// otherwise open on a feed they cannot read. English stays on everything
/// because it is also the interface everyone else falls back to.
const LANGUAGE_FOR: Record<Locale, string> = { ko: 'korean', ja: 'japanese', en: 'all' }

/// Read once at load: switching the interface later leaves the filter alone
/// until the next launch, and a filter the reader saved is never replaced.
const DEFAULTS: Stored = {
  language: LANGUAGE_FOR[startingLocale()],
  kind: 'all',
  order: 'default',
}

/// Only the fields the reader picked: a field left out keeps following the
/// default, so changing the kind alone does not pin the language the launch
/// happened to derive from the interface.
function read(): Partial<Stored> {
  const raw = kept(STORED)
  if (!raw) return {}
  try {
    const parsed: unknown = JSON.parse(raw)
    if (typeof parsed !== 'object' || parsed === null) return {}
    const fields = parsed as Record<string, unknown>
    const found: Partial<Stored> = {}
    if (typeof fields.language === 'string') found.language = fields.language
    if (typeof fields.kind === 'string') found.kind = fields.kind
    if (isOrder(fields.order)) found.order = fields.order
    return found
  } catch {
    return {}
  }
}

const chosen: Partial<Stored> = read()

export const preferred: Stored = { ...DEFAULTS, ...chosen }

/// The filters a reader has picked since the program opened. One standing
/// from the defaults or from an earlier launch is still in force, but it is
/// not something they chose for the search in front of them, so a search
/// it empties says so.
export const pickedThisVisit = new Set<'language' | 'kind'>()

type Filtered = { language: string; kind: string }

/// The filters narrowing this search that the reader did not set for it:
/// the address does not name them, they did not pick them this time, and
/// they narrow at all.
export function unpickedFilters(state: Filtered): ('language' | 'kind')[] {
  return (['language', 'kind'] as const).filter(
    (field) =>
      state[field] !== 'all' && state[field] === preferred[field] && !pickedThisVisit.has(field),
  )
}

/// Merges onto what is stored at write time, not at load, so a tab opened
/// earlier cannot drop a filter another tab saved since.
export function remember(next: Partial<Stored>) {
  const picked: Partial<Stored> = {}
  if (next.language !== undefined) {
    picked.language = next.language
    pickedThisVisit.add('language')
  }
  if (next.kind !== undefined) {
    picked.kind = next.kind
    pickedThisVisit.add('kind')
  }
  if (next.order !== undefined) picked.order = next.order
  Object.assign(chosen, read(), picked)
  Object.assign(preferred, chosen)
  keep(STORED, JSON.stringify(chosen))
}
