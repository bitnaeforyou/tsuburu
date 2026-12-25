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

/// The value a counted message is counted by, where it is not `n`.
const COUNTED_BY: Partial<Record<Key, string>> = {
  'card.downloadedPart': 'pages',
  'gallery.onDisk': 'pages',
  'corpus.searchable': 'works',
  'corpus.updated': 'works',
  'dialogue.cacheSummary': 'works',
  'dialogue.forgetConfirm': 'works',
  'dialogue.huntQueued': 'found',
  'dialogue.importQueued': 'found',
  'dialogue.artifactStarted': 'chunks',
  'dialogue.exported': 'files',
  'dialogue.exportedHere': 'files',
}

/// One formatter per interface language, built the first time it is asked
/// for: a results grid says a count and a language on every card.
function perLocale<T>(make: (locale: Locale) => T): (locale: Locale) => T {
  const made = new Map<Locale, T>()
  return (locale) => {
    const held = made.get(locale)
    if (held !== undefined) return held
    const fresh = make(locale)
    made.set(locale, fresh)
    return fresh
  }
}

const pluralRules = perLocale((locale) => new Intl.PluralRules(locale))

/// The key to say a count with: `<key>.one` where the catalogue has one and
/// the interface language calls this number singular, else the key itself.
///
/// The count may arrive already grouped (`number()` gives `1,001`), so it is
/// read back from its digits. Languages with no singular form never pick it.
function counted(key: Key, values: Record<string, string | number>): Key {
  const one = `${key}.one` as Key
  if (!(one in MESSAGES)) return key
  const count = values[COUNTED_BY[key] ?? 'n']
  if (count === undefined) return key
  const digits = Number(String(count).replace(/\D/g, ''))
  const rule = pluralRules(i18n.locale).select(digits)
  return rule === 'one' ? one : key
}

export function t(key: Key, values?: Record<string, string | number>): string {
  if (!values) return CATALOGUE[i18n.locale][key]
  return filled(CATALOGUE[i18n.locale][counted(key, values)], values)
}

function filled(message: string, values: Record<string, string | number>): string {
  return message.replace(/\{(\w+)\}/g, (whole, name: string) =>
    name in values ? String(values[name]) : whole,
  )
}

/// A message as the text before and after one of its values, so that value
/// can be marked up on its own inside the sentence: what the reader typed
/// carries the `lang` of its script, not the interface's.
export function tAround(
  key: Key,
  name: string,
  values: Record<string, string | number>,
): [before: string, after: string] {
  const message: string = CATALOGUE[i18n.locale][counted(key, values)]
  const at = message.indexOf(`{${name}}`)
  if (at < 0) return [filled(message, values), '']
  return [
    filled(message.slice(0, at), values),
    filled(message.slice(at + name.length + 2), values),
  ]
}

/// A kind of work in the interface language. hitomi can add a kind this
/// interface has no word for yet; it is then shown as hitomi writes it.
export function kindName(kind: string): string {
  const key = `kind.${kind}` as Key
  return key in MESSAGES ? t(key) : kind
}

/// hitomi's language names as BCP 47 tags, so the platform can say the
/// ones the catalogue has no word for.
const LANGUAGE_TAGS: Record<string, string> = {
  albanian: 'sq',
  arabic: 'ar',
  bulgarian: 'bg',
  burmese: 'my',
  catalan: 'ca',
  cebuano: 'ceb',
  chinese: 'zh',
  czech: 'cs',
  danish: 'da',
  dutch: 'nl',
  english: 'en',
  esperanto: 'eo',
  estonian: 'et',
  finnish: 'fi',
  french: 'fr',
  german: 'de',
  greek: 'el',
  hebrew: 'he',
  hindi: 'hi',
  hungarian: 'hu',
  icelandic: 'is',
  indonesian: 'id',
  italian: 'it',
  japanese: 'ja',
  javanese: 'jv',
  korean: 'ko',
  latin: 'la',
  mongolian: 'mn',
  norwegian: 'no',
  persian: 'fa',
  polish: 'pl',
  portuguese: 'pt',
  romanian: 'ro',
  russian: 'ru',
  serbian: 'sr',
  slovak: 'sk',
  spanish: 'es',
  swedish: 'sv',
  tagalog: 'tl',
  thai: 'th',
  turkish: 'tr',
  ukrainian: 'uk',
  vietnamese: 'vi',
}

/// Whether a table has this key itself, so a name such as `constructor`
/// cannot reach the prototype and come back as a function. Not
/// `Object.hasOwn`: it is ES2022, past the ES2021 library the type check
/// allows while no Android WebView minimum is named.
function hasOwnKey(table: object, key: string): boolean {
  return Object.prototype.hasOwnProperty.call(table, key)
}

const languageNames = perLocale(
  (locale) => new Intl.DisplayNames([locale], { type: 'language', fallback: 'none' }),
)

/// What the platform calls a language in the interface language, or
/// nothing where it cannot say. iOS before 14.5 has no `Intl.DisplayNames`.
function platformLanguageName(tag: string): string | undefined {
  if (typeof Intl.DisplayNames !== 'function') return undefined
  try {
    const said = languageNames(i18n.locale).of(tag)
    return said || undefined
  } catch {
    // A tag this engine's data does not cover is the same as no name.
    return undefined
  }
}

/// A language in the interface language. hitomi names them in lowercase
/// English: the catalogue says the filter languages, the platform the rest,
/// and one neither knows is shown as hitomi writes it.
export function languageName(language: string): string {
  const key = `lang.${language.toLowerCase()}` as Key
  if (hasOwnKey(MESSAGES, key)) return t(key)
  const tag = languageTag(language)
  return (tag && platformLanguageName(tag)) || language
}

/// A work's language as the BCP 47 tag its text is marked with, so the
/// browser breaks and shapes it as that language rather than the
/// interface's. Nothing for a language hitomi did not name or this table
/// does not know: the text then inherits the interface language, as before.
export function languageTag(language: string | null | undefined): string | undefined {
  if (!language) return undefined
  const key = language.toLowerCase()
  return hasOwnKey(LANGUAGE_TAGS, key) ? LANGUAGE_TAGS[key] : undefined
}

const HANGUL = /\p{Script=Hangul}/u
const KANA = /[\p{Script=Hiragana}\p{Script=Katakana}]/u

/// The tag a piece of work content is marked with: the script it is written
/// in first, the work's language second. A work's language says what it was
/// translated into, not what each string holds; a Korean work can carry a
/// Japanese title and a second title in Hangul. Hangul and kana each belong
/// to one language, so they decide; Han and Latin say nothing on their own,
/// so the work's language does. Nothing when neither says, and the text then
/// inherits the interface language. Nothing for missing text either: what
/// stands in for it (`#12`) is the interface's, not the work's.
export function contentTag(
  text: string | null | undefined,
  language?: string | null,
): string | undefined {
  if (!text) return undefined
  if (HANGUL.test(text)) return 'ko'
  if (KANA.test(text)) return 'ja'
  return languageTag(language)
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
