/// What a reader who has never searched is shown above the first screen.

import { keep, kept } from './kept'
import type { Locale } from './locale'

/// Set once the strip has done its job: closed, or a first search made.
export const FIRST_RUN_OVER = 'tsuburu.firstRun.over'

/// A search to try, as shown and as asked.
export type Example = { shown: string; query: string }

// Neutral tags only: these are the first words a new reader sees, on any
// screen, in front of anyone. Korean is asked in Korean because the server
// translates it and shows the reader what it became; Japanese has no such
// dictionary, so it asks hitomi's own word.
const EXAMPLES: Record<Locale, Example[]> = {
  en: [
    { shown: 'glasses', query: 'glasses' },
    { shown: 'ponytail', query: 'ponytail' },
    { shown: 'comedy', query: 'comedy' },
  ],
  ko: [
    { shown: '안경', query: '안경' },
    { shown: '포니테일', query: '포니테일' },
    { shown: '코미디', query: '코미디' },
  ],
  ja: [
    { shown: 'メガネ', query: 'glasses' },
    { shown: 'ポニーテール', query: 'ponytail' },
    { shown: 'コメディ', query: 'comedy' },
  ],
}

export function examples(locale: Locale): Example[] {
  return EXAMPLES[locale]
}

export function firstRunOver(): boolean {
  return kept(FIRST_RUN_OVER) === 'yes'
}

export function endFirstRun() {
  keep(FIRST_RUN_OVER, 'yes')
}
