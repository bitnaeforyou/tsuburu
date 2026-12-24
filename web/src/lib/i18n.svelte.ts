/// Interface language. Content stays in whatever language hitomi holds it in;
/// this is only the wording around it.

import { forget as forgetCards } from './cards.svelte'
import { forget as forgetResults } from './results.svelte'
import { en } from './locales/en'
import { ko } from './locales/ko'
import { ja } from './locales/ja'
import { STORED_LOCALE, startingLocale, type Locale } from './locale'

/// The English catalogue doubles as the list of keys that exist, so a code
/// the server invents without a translation falls back rather than showing
/// the key itself.
export const MESSAGES = en
export type Key = keyof typeof en
/// Values are plain strings: the English file is `as const` so that its keys
/// are exact, not so that its wording becomes a type.
export type Messages = Record<Key, string>

export { LOCALES, type Locale } from './locale'

const CATALOGUE: Record<Locale, Messages> = { en, ko, ja }

class I18n {
  locale = $state<Locale>(startingLocale())

  constructor() {
    // `set` is only called when someone picks; the language we start in is
    // just as much the document's language, and quoting, hyphenation and
    // every screen reader's pronunciation read it from there.
    document.documentElement.lang = this.locale
  }

  set(locale: Locale) {
    if (locale === this.locale) return
    this.locale = locale
    document.documentElement.lang = locale
    // A card carries its tags, and those come back in the language they were
    // asked for; what is held was asked for in the old one.
    forgetCards()
    forgetResults()
    try {
      localStorage.setItem(STORED_LOCALE, locale)
    } catch {
      // The choice lasts for this session only, which is better than failing.
    }
  }
}

export const i18n = new I18n()

/// Groups digits the way the interface language does, not the browser.
export function number(value: number): string {
  return value.toLocaleString(i18n.locale)
}

export function t(key: Key, values?: Record<string, string | number>): string {
  const message: string = CATALOGUE[i18n.locale][key]
  if (!values) return message
  return message.replace(/\{(\w+)\}/g, (whole, name: string) =>
    name in values ? String(values[name]) : whole,
  )
}

/// A kind of work in the interface language. hitomi can add a kind this
/// interface has no word for yet; it is then shown as hitomi writes it.
export function kindName(kind: string): string {
  const key = `kind.${kind}` as Key
  return key in MESSAGES ? t(key) : kind
}

/// A language in the interface language. hitomi names them in lowercase
/// English; one it adds before the catalogue catches up is shown that way.
export function languageName(language: string): string {
  const key = `lang.${language}` as Key
  return key in MESSAGES ? t(key) : language
}

/// A word as `female:glasses` or `artist:someone`, with the namespace said
/// in the interface language. For showing only: what is searched keeps
/// hitomi's own prefix.
export function namespaced(word: string): string {
  const [namespace, rest] = word.split(/:(.*)/s, 2)
  if (rest === undefined) return word
  const key = `namespace.${namespace}` as Key
  return key in MESSAGES ? `${t(key)}:${rest}` : word
}
