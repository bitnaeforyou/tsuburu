/// Which interface language a launch starts in, with nothing imported, so the
/// modules that load before the interface itself can ask too.

export const LOCALES = { en: 'English', ko: '한국어', ja: '日本語' } as const
export type Locale = keyof typeof LOCALES

export const STORED_LOCALE = 'tsuburu.locale'

export function isLocale(value: string): value is Locale {
  // Not `Object.hasOwn`: WKWebView before iOS 15.4 lacks it, and this runs
  // at module load, so a throw here blanks the whole interface.
  return Object.prototype.hasOwnProperty.call(LOCALES, value)
}

/// The saved choice, else the first of the browser's languages we speak.
export function startingLocale(): Locale {
  try {
    const saved = localStorage.getItem(STORED_LOCALE)
    if (saved && isLocale(saved)) return saved
  } catch {
    // Private windows refuse storage; the browser's own list still works.
  }
  const tags = navigator.languages?.length ? navigator.languages : [navigator.language]
  for (const tag of tags) {
    const base = tag.toLowerCase().split('-')[0]
    if (isLocale(base)) return base
  }
  return 'en'
}
