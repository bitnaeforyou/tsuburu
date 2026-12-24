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

function read(): Stored {
  const raw = kept(STORED)
  if (!raw) return { ...DEFAULTS }
  try {
    const parsed = JSON.parse(raw) as Partial<Stored>
    return {
      language: typeof parsed.language === 'string' ? parsed.language : DEFAULTS.language,
      kind: typeof parsed.kind === 'string' ? parsed.kind : DEFAULTS.kind,
      order: isOrder(parsed.order) ? parsed.order : DEFAULTS.order,
    }
  } catch {
    return { ...DEFAULTS }
  }
}

export const preferred: Stored = read()

export function remember(next: Partial<Stored>) {
  if (next.language !== undefined) preferred.language = next.language
  if (next.kind !== undefined) preferred.kind = next.kind
  if (next.order !== undefined) preferred.order = next.order
  keep(STORED, JSON.stringify(preferred))
}
