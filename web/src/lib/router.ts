// 해시 라우터. 주소로 하는 일이 화면을 고르는 것뿐이라 라이브러리를 쓰지 않는다.
//
// 정렬과 필터도 해시에 담는다. 그래야 뒤로가기와 새로고침, 링크 공유가
// 사용자가 기대하는 대로 동작한다.

import { meaningSearchOffered } from './meaning'
import { isOrder, preferred, type Order } from './preferences'

export type Sort = 'date' | 'today' | 'week' | 'month' | 'year'

export type Scope = 'all' | 'hitomi' | 'local' | 'dialogue'

/// Two ways to ask the dialogue: the words as written, or what they mean.
export type Mode = 'words' | 'meaning'

export type SearchState = {
  query: string
  sort: Sort
  language: string
  kind: string
  /**
   * `all` asks every source at once and shows them in sections; the rest
   * narrow to one - hitomi's tag index, the metadata snapshot, or the
   * recognised dialogue.
   */
  scope: Scope
  /** Only the dialogue can be asked either way; elsewhere this is ignored. */
  mode: Mode
  /** What the reader asked for; `effectiveOrder` says whether it applies. */
  order: Order
}

export type Route =
  | ({ name: 'search' } & SearchState)
  | { name: 'gallery'; id: number; page: number | null }
  | { name: 'favorites' }
  | { name: 'history' }
  | { name: 'settings' }
  | { name: 'artist'; artist: string }
  | { name: 'series'; series: string }
  | { name: 'downloads' }
  | { name: 'keyword'; word: string }

const SORTS: Sort[] = ['date', 'today', 'week', 'month', 'year']
const MODES: Mode[] = meaningSearchOffered ? ['words', 'meaning'] : ['words']
const SCOPES: Scope[] = ['all', 'hitomi', 'local', 'dialogue']

function asScope(value: string | null): Scope {
  return value && (SCOPES as string[]).includes(value) ? (value as Scope) : 'all'
}

export const defaultSearch: SearchState = {
  query: '',
  sort: 'date',
  language: 'all',
  kind: 'all',
  scope: 'all',
  mode: 'words',
  order: 'default',
}

/// A name as the address carries it. One typed or pasted by hand need not be
/// valid percent-encoding, and a stray `%` must not stop the app from starting.
function decodeName(encoded: string): string {
  try {
    return decodeURIComponent(encoded)
  } catch {
    return encoded
  }
}

/// The page an address opens at. Anything but a whole number names no page the
/// reader could index, so the work opens as if none had been given.
function pageIn(value: string | null): number | null {
  if (!value) return null
  const page = Number(value)
  return Number.isInteger(page) ? page : null
}

export function parse(hash: string): Route {
  const path = hash.replace(/^#/, '') || '/'
  const [head, rawParams] = path.split('?', 2)

  const params = new URLSearchParams(rawParams ?? '')
  const gallery = /^\/g\/(\d+)$/.exec(head)
  if (gallery) {
    return { name: 'gallery', id: Number(gallery[1]), page: pageIn(params.get('p')) }
  }
  if (head === '/favorites') return { name: 'favorites' }
  if (head === '/history') return { name: 'history' }
  if (head === '/settings') return { name: 'settings' }
  // The dialogue had a screen of its own before the searching moved to the one
  // box and the rest became settings. Its old addresses still lead somewhere.
  if (head === '/dialogue') {
    const asked = params.get('q')
    if (!asked) return { name: 'settings' }
    return { name: 'search', ...defaultSearch, ...preferred, query: asked, scope: 'dialogue' }
  }
  if (head === '/downloads') return { name: 'downloads' }
  const artist = /^\/artist\/(.+)$/.exec(head)
  if (artist) return { name: 'artist', artist: decodeName(artist[1]) }
  const series = /^\/series\/(.+)$/.exec(head)
  if (series) return { name: 'series', series: decodeName(series[1]) }
  const keyword = /^\/keyword\/(.+)$/.exec(head)
  if (keyword) return { name: 'keyword', word: decodeName(keyword[1]) }

  const sort = params.get('sort') as Sort | null
  const mode = params.get('mode') as Mode | null
  const order = params.get('order')
  return {
    name: 'search',
    query: params.get('q') ?? '',
    sort: sort && SORTS.includes(sort) ? sort : 'date',
    language: params.get('language') || preferred.language,
    kind: params.get('kind') || preferred.kind,
    scope: asScope(params.get('scope')),
    mode: mode && MODES.includes(mode) ? mode : 'words',
    order: isOrder(order) ? order : preferred.order,
  }
}

export function toSearch(state: Partial<SearchState> = {}): string {
  // The reader's usual language and kind stand in for the defaults, so a
  // bare address means "what I read" rather than "everything".
  const merged = { ...defaultSearch, ...preferred, ...state }
  const params = new URLSearchParams()
  if (merged.query) params.set('q', merged.query)
  if (merged.sort !== 'date') params.set('sort', merged.sort)
  // Against what this reader usually asks for, not against `all`: leaving it
  // out is what makes the next launch pick the preference back up.
  if (merged.language !== preferred.language) params.set('language', merged.language)
  if (merged.kind !== preferred.kind) params.set('kind', merged.kind)
  if (merged.scope !== defaultSearch.scope) params.set('scope', merged.scope)
  if (merged.mode !== defaultSearch.mode) params.set('mode', merged.mode)
  if (merged.order !== preferred.order) params.set('order', merged.order)
  const query = params.toString()
  return query ? `#/?${query}` : '#/'
}

/// The order a search is actually asked in.
///
/// Lowest number first is only offered where the server can give it over the
/// whole answer: a tag search by date that names at least one thing to look
/// for, or the dialogue asked for a phrase word for word. Popularity is a
/// ranking, a browse or a query of exclusions alone has no list to sort, and
/// the local snapshot and meaning mode keep their own order.
export function effectiveOrder(state: SearchState): Order {
  if (state.order === 'default') return 'default'
  if (state.scope === 'dialogue') {
    return state.mode === 'words' && state.query.trim() !== '' ? state.order : 'default'
  }
  if (state.scope === 'local' || state.sort !== 'date') return 'default'
  return includesWord(state.query) ? state.order : 'default'
}

/// Whether lowest number first can apply here, so the choice is worth showing.
export function canPickOrder(state: SearchState): boolean {
  return effectiveOrder({ ...state, order: 'asc' }) === 'asc'
}

/// Whether a query names something to include, not only things to leave out.
function includesWord(query: string): boolean {
  return query.split(/\s+/).some((word) => word !== '' && !/^-./.test(word))
}

export function toGallery(id: number, page?: number): string {
  return page !== undefined ? `#/g/${id}?p=${page}` : `#/g/${id}`
}

/// The query with one typed word put in place of another, every time it
/// appears, and the rest left as typed.
export function swapped(query: string, from: string, to: string): string {
  return query
    .split(/\s+/)
    .map((word) => (word === from ? to : word))
    .join(' ')
}

/// The gallery a query names outright, rather than describes.
///
/// hitomi's index maps words to works, so a number is not a search term in it
/// at all: it is an address. Someone who pastes one - or the page it came
/// from - means open that, and searching for it can only ever find nothing.
/// Four digits or fewer stay a search, because a year is a thing people look
/// for and a gallery that old is not.
export function galleryNamed(query: string): number | null {
  const text = query.trim()
  if (text === '' || /\s/.test(text)) return null

  const bare = /^#?(\d{5,})$/.exec(text)
  if (bare) return Number(bare[1])

  if (!/(^|\/\/|\.)hitomi\.la\//i.test(text)) return null
  const address = text.replace(/[?#].*$/, '').replace(/\.html$/i, '')
  const found = /(?:^|[-/])(\d{5,})$/.exec(address)
  return found ? Number(found[1]) : null
}

/// Every work a pasted list names, and what in it named none.
///
/// For asking for several at once: numbers or hitomi addresses, split by
/// commas, spaces or lines however they came. A number is taken at any
/// length here, unlike in the search box, where a short one is as likely
/// to be a word being looked for.
export function galleriesNamed(text: string): { ids: number[]; unknown: string[] } {
  const ids: number[] = []
  const unknown: string[] = []
  for (const piece of text.split(/[\s,]+/)) {
    if (!piece) continue
    const bare = /^#?(\d+)$/.exec(piece)
    const id = bare ? Number(bare[1]) : galleryNamed(piece)
    if (id === null || id <= 0) unknown.push(piece)
    else if (!ids.includes(id)) ids.push(id)
  }
  return { ids, unknown }
}

/// A series, on a screen of its own. hitomi's search index has no term for
/// one, but it keeps a list per name beside it, which is what that screen
/// reads - so this works with nothing imported.
export function toSeries(name: string): string {
  return `#/series/${encodeURIComponent(name)}`
}

export function toArtist(name: string): string {
  return `#/artist/${encodeURIComponent(name)}`
}

/// A search for everything under one name hitomi indexes by.
///
/// Groups and characters have no screen of their own the way an artist and a
/// series do, and they do not need one: hitomi keeps a list per name and the
/// search reads it. Underscores because that is how hitomi writes a term
/// with a space in it, and how the search box has to receive one.
export function toTerm(namespace: string, name: string): string {
  return toSearch({ query: `${namespace}:${name.replace(/ /g, '_')}` })
}

export function toKeyword(word: string): string {
  return `#/keyword/${encodeURIComponent(word)}`
}

export function toSettings(): string {
  return '#/settings'
}

/// The dialogue is asked for in the one search box like everything else; this
/// is the address that narrows it to that source.
export function toDialogue(query = '', mode: Mode = 'words'): string {
  return toSearch({ query, scope: 'dialogue', mode })
}
