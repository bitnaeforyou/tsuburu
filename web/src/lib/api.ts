import { i18n } from './i18n.svelte'
import type { Order } from './preferences'

export type ApiErrorKind = 'format_changed' | 'network' | 'bad_request' | 'storage' | 'unsupported' | 'unavailable'

export class ApiError extends Error {
  constructor(
    readonly kind: ApiErrorKind,
    message: string,
    /**
     * Names the few failures the reader can act on, so the interface can
     * say what to do in their language. The message stays English: it is
     * the diagnostic underneath.
     */
    readonly code?: string,
  ) {
    super(message)
  }
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  let response: Response
  try {
    response = await fetch(path, init)
  } catch (cause) {
    if ((cause as Error).name === 'AbortError') throw cause
    throw new ApiError('network', 'could not reach the tsuburu server')
  }

  if (!response.ok) {
    const body = await response.json().catch(() => null)
    throw new ApiError(
      body?.error ?? 'network',
      body?.message ?? `request failed with ${response.status}`,
      body?.code,
    )
  }
  return response.json() as Promise<T>
}

function send<T>(method: string, path: string, body?: unknown): Promise<T> {
  return request<T>(path, {
    method,
    headers: { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
}

export type Term = {
  input: string
  used: string
  alternatives: string[]
  translated: boolean
  excluded: boolean
  /** Dictionary phrases containing a Korean word it does not have. */
  nearby?: { used: string; korean: string }[]
  /**
   * Set only when the search found nothing: the tag one edit away that
   * hitomi confirmed it keeps under the namespace typed, with works in it,
   * as it would be typed. Never on an excluded term. Offered, never
   * searched in its place.
   */
  meant?: string
}

export type SearchResponse = {
  total: number
  ids: number[]
  terms: Term[]
  /** Whether the first-screen tags narrowed this browse. */
  narrowed: boolean
}

export type Card = {
  id: number
  title: string | null
  kind: string | null
  language: string | null
  pages: number
  artists: string[]
  groups: string[]
  tags: string[]
  /// Whether hitomi still lists it. Absent until the list has been read.
  listed?: boolean
  thumbnail: string | null
}

export type Page = { src: string; width: number; height: number }

export type Gallery = {
  id: number
  title: string | null
  japanese_title: string | null
  kind: string | null
  language: string | null
  date: string | null
  tags: string[]
  artists: string[]
  groups: string[]
  characters: string[]
  series: string[]
  pages: Page[]
}

export type Summary = {
  id: number
  title: string | null
  language: string | null
  kind: string | null
  pages: number
  thumbnail_hash: string | null
  /// Whether the cover is wider than it is tall, which decides which of
  /// hitomi's two thumbnail sizes it is asked for.
  wide?: boolean
}

export type Favorite = Summary & { added_at: number; folder?: string | null }
export type Folder = { name: string; works: number }
export type HistoryEntry = Summary & { last_seen_at: number; last_page: number }

export type SearchParams = {
  q: string
  offset: number
  limit: number
  sort?: string
  language?: string
  kind?: string
}

/// Throws away what the server has already read from hitomi.
///
/// Answered from memory, a search made an hour ago still shows what hitomi
/// held an hour ago. This is what the reload on the search screen presses.
///
/// It declares a JSON content type though it sends no body: a POST without
/// one, or with a type a form could send, is one any page could make
/// cross-site without the browser asking first, which the server refuses
/// when nothing says where the request came from.
export async function refresh(): Promise<void> {
  await fetch('/api/refresh', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
  })
}

/// Asks hitomi's index. `order` is the one `effectiveOrder` settled on: the
/// server refuses lowest-number-first where it cannot give it.
export function search(
  params: SearchParams,
  order: Order,
  signal?: AbortSignal,
): Promise<SearchResponse> {
  const search = new URLSearchParams({
    q: params.q,
    offset: String(params.offset),
    limit: String(params.limit),
  })
  if (params.sort && params.sort !== 'date') search.set('sort', params.sort)
  if (params.language && params.language !== 'all') search.set('language', params.language)
  if (params.kind && params.kind !== 'all') search.set('kind', params.kind)
  if (order !== 'default') search.set('order', order)
  return request(`/api/search?${search}`, { signal })
}

/// What to say the tags in.
///
/// hitomi's vocabulary is English - `mosaic censorship`, `sole female` - and
/// the dictionary that lets a Korean reader search in Korean can say them
/// back the same way. It follows the interface language rather than being a
/// setting of its own: someone reading the program in Korean is the someone
/// this is for. A tag the dictionary does not know stays as hitomi wrote it.
function said(): string {
  return `lang=${encodeURIComponent(i18n.locale)}`
}

export type Word = {
  used: string
  shown: string
  /// How many works hitomi lists under it, where it was asked. The list is
  /// ordered by this.
  works?: number
}

/// Words the reader might have meant, while they are still typing one. Read
/// out of the dictionary, so it needs nothing imported.
export function words(q: string, signal?: AbortSignal): Promise<Word[]> {
  return request(`/api/words?q=${encodeURIComponent(q)}&${said()}`, { signal })
}

export function cards(ids: number[], signal?: AbortSignal): Promise<Card[]> {
  return request(`/api/cards?ids=${ids.join(',')}&${said()}`, { signal })
}

export function gallery(id: number, signal?: AbortSignal): Promise<Gallery> {
  return request(`/api/gallery/${id}?${said()}`, { signal })
}

// --- 라이브러리 ---

export function favorites(): Promise<{ items: Favorite[] }> {
  return request('/api/favorites')
}

export function addFavorite(id: number, summary: Omit<Summary, 'id'>): Promise<Favorite> {
  return send('PUT', `/api/favorites/${id}`, summary)
}

export function removeFavorite(id: number): Promise<{ removed: boolean }> {
  return send('DELETE', `/api/favorites/${id}`)
}

/// Shelves are only their names and the works that name them, so there is
/// nothing to create and none is left behind empty.
export function folders(): Promise<Folder[]> {
  return request('/api/folders')
}

/// A shelf exists because the reader made one, not because something is on
/// it: emptying one leaves it there for the next thing.
export function addFolder(name: string): Promise<Folder[]> {
  return send('POST', '/api/folders', { name })
}

export function renameFolder(name: string, to: string): Promise<Folder[]> {
  return send('POST', '/api/folders', { name, to })
}

export function removeFolder(name: string): Promise<Folder[]> {
  return send('DELETE', `/api/folders/name/${encodeURIComponent(name)}`)
}

/// Addressed by the work: the downloads screen files the same works, and a
/// work can be filed without being starred at all.
export function setFolder(id: number, folder: string | null): Promise<Filed> {
  return send('PUT', `/api/folders/${id}`, { folder })
}

export type Filed = { id: number; folder: string | null }

export type HiddenTags = { tags: string[] }

/// Tags no screen ever shows, whatever was asked for.
export function hiddenTags(): Promise<HiddenTags> {
  return request('/api/hidden')
}

export function setHiddenTags(tags: string[]): Promise<HiddenTags> {
  return send('PUT', '/api/hidden', { tags })
}

/// Tags the first screen keeps to: a work needs only one of them to be shown
/// when nothing has been searched for.
export function homeTags(): Promise<HiddenTags> {
  return request('/api/home')
}

export function setHomeTags(tags: string[]): Promise<HiddenTags> {
  return send('PUT', '/api/home', { tags })
}

export type KeptCards = { cards: number }

/// Covers and titles held from earlier runs, and throwing them away.
export function keptCards(): Promise<KeptCards> {
  return request('/api/kept')
}

export function forgetKeptCards(): Promise<KeptCards> {
  return send('DELETE', '/api/kept')
}

export function history(): Promise<{ items: HistoryEntry[] }> {
  return request('/api/history')
}

export function recordProgress(
  id: number,
  page: number,
  summary: Omit<Summary, 'id'>,
): Promise<HistoryEntry> {
  // Kept alive because the page sends it once more as it goes away, and a
  // request without it is cancelled with the page.
  return sendKeptAlive('PUT', `/api/history/${id}`, { page, ...summary })
}

export function clearHistory(): Promise<{ removed: boolean }> {
  return send('DELETE', '/api/history')
}

/// What the page keeps between visits about what was looked for, held in
/// the server's history file.
export type Traces = {
  searches: string[]
  /// The page's own kept result lists, as it sent them.
  results: unknown[]
  /// Screen key and scroll offset, oldest written first.
  scroll: [string, number][]
}

/// fetch keeps at most 64 KiB of `keepalive` bodies in flight. `traces.ts`
/// sends its writes one after another, and a progress save is a few hundred
/// bytes even when a restore sends several at once, so this stays under that
/// limit.
const KEEPALIVE_MAX_BYTES = 60_000

/// A write that should still land if the window is taken away right after,
/// as a phone does when it needs the memory.
function sendKeptAlive<T>(method: string, path: string, body?: unknown): Promise<T> {
  const text = body === undefined ? undefined : JSON.stringify(body)
  const bytes = text === undefined ? 0 : new TextEncoder().encode(text).length
  return request<T>(path, {
    method,
    headers: { 'content-type': 'application/json' },
    body: text,
    keepalive: bytes < KEEPALIVE_MAX_BYTES,
  })
}

export function traces(signal?: AbortSignal): Promise<Traces> {
  return request('/api/traces', { signal })
}

export function rememberSearch(query: string): Promise<{ searches: string[] }> {
  return sendKeptAlive('POST', '/api/traces/searches', { query })
}

/// Forgets one recent search, or all of them when none is named.
export function forgetSearches(query?: string): Promise<{ searches: string[] }> {
  const asked = query === undefined ? '' : `?query=${encodeURIComponent(query)}`
  return sendKeptAlive('DELETE', `/api/traces/searches${asked}`)
}

export function keepResults(rows: unknown[]): Promise<{ kept: number }> {
  return sendKeptAlive('PUT', '/api/traces/results', rows)
}

export function markScroll(key: string, y: number): Promise<unknown> {
  return sendKeptAlive('PUT', '/api/traces/scroll', { key, y })
}

/// Adds traces kept elsewhere to the stored ones; what is stored wins, and
/// the same traces twice is the same as once. Answers after the write is
/// committed, with everything now kept.
export function takeInTraces(old: Partial<Traces>, signal?: AbortSignal): Promise<Traces> {
  return request('/api/traces/import', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(old),
    signal,
  })
}

// --- dialogue ---

export type GrinderSettings = {
  enabled: boolean
  language: string
  kinds: string[]
  bytes_per_second: number
  reindex_imported: boolean
  read_indexing: boolean
}

export type GrinderStatus = {
  running: boolean
  current: number | null
  current_title: string | null
  pages_per_second: number
  last_error: string | null
  galleries_this_session: number
  /// The store refused a write or a read, so indexing (the sweep and pages
  /// the reader opens) has stopped until tsuburu is started again. redb
  /// refuses every write on a handle after one failed, and only a new
  /// process opens a new one.
  needs_restart: boolean
}

export type Counts = { pending: number; done: number; failed: number }

export type Coverage = {
  top_1k: number
  top_10k: number
  top_10k_total: number
  done: number
  total: number
}

export type DialogueStatus = {
  /** Whether dialogue can be searched at all. */
  supported: boolean
  /**
   * Whether this machine can add to the index from pictures. False on a
   * phone, which can still fetch the published corpus and search it.
   */
  recognition: boolean
  // What the platform is missing, when installing it would help.
  note?: string
  settings?: GrinderSettings
  status?: GrinderStatus
  counts?: Counts
  coverage?: Coverage
  import?: ImportProgress
}

export type DialogueHit = {
  gallery_id: number
  page: number
  score: number
  exact: boolean
  snippet: string[]
  /** Other galleries carrying the same passage: re-uploads of one work. */
  also?: number[]
  /** The other pages of this work that say it too. */
  elsewhere?: number[]
}

export function dialogueStatus(): Promise<DialogueStatus> {
  return request('/api/dialogue/status')
}

export type CorpusState = {
  available: boolean
  /** How many published shards are already in, running or not. */
  taken?: number
  state: 'idle' | 'fetching' | 'ready' | 'failed'
  done?: number
  total?: number
  works?: number
  bytes_done?: number
  bytes_total?: number
  /** How long fetching has taken so far. */
  seconds?: number
  error?: string
  /** Names a refusal the screen explains as `error.code.<code>`. */
  code?: string
}

export function corpusState(): Promise<CorpusState> {
  return request('/api/dialogue/corpus')
}

export function fetchCorpus(): Promise<CorpusState> {
  return send('POST', '/api/dialogue/corpus')
}

export function updateGrinder(settings: GrinderSettings): Promise<GrinderSettings> {
  return send('PUT', '/api/dialogue/settings', settings)
}

export type DialoguePage = {
  hits: DialogueHit[]
  /// How many works said it.
  total: number
  /// How far into that a reader can page. Past it the phrase wants
  /// narrowing rather than another page.
  reachable: number
  counts: Counts
  /** Whether the first-screen tags narrowed this search. */
  narrowed: boolean
}

export function dialogueSearch(
  q: string,
  offset: number,
  limit: number,
  order: Order,
  signal?: AbortSignal,
): Promise<DialoguePage> {
  const params = new URLSearchParams({ q, offset: String(offset), limit: String(limit) })
  if (order !== 'default') params.set('order', order)
  return request(`/api/dialogue/search?${params}`, { signal })
}

export function enqueueDialogue(
  text: string,
  force = false,
): Promise<{ found: number; added: number }> {
  return send('POST', '/api/dialogue/enqueue', { text, priority: 'imported', force })
}

export function huntDialogue(body: {
  q: string
  language?: string
  kind?: string
  limit?: number
  force?: boolean
}): Promise<{ found: number; added: number }> {
  return send('POST', '/api/dialogue/hunt', body)
}

// --- shard exchange ---

export type ShardFile = { name: string; bytes: number; galleries: number }
/// `removed` counts files an earlier export wrote that were removed since the
/// last export, because a work in them has become the reader's since;
/// `withdrawn` counts such files that could not be removed and are no longer
/// offered.
export type ShardListing = { directory: string; files: ShardFile[]; removed: number; withdrawn: number }
export type ImportSummary = { galleries: number; added: number; skipped: number }

export function exportShards(backgroundOnly: boolean): Promise<ShardListing> {
  return send('POST', '/api/dialogue/export', { background_only: backgroundOnly })
}

export function shardUrl(name: string): string {
  return `/api/dialogue/shards/${encodeURIComponent(name)}`
}

/// What is already in the shard directory, so a restart does not lose sight
/// of files that are still there.
export function storedShards(): Promise<ShardListing> {
  return request('/api/dialogue/shards')
}

export function handOverShards(names: string[]): Promise<HandoffState> {
  return send('POST', '/api/dialogue/shards/hand-over', { names })
}

/// Shard-named files in the shard folder that no export of this program
/// recorded: left by an earlier version, or put there by someone.
/// A shard-named file no export recorded, as it was when counted. Sent back
/// unchanged to remove it; `modified` is opaque to the page.
export type OldShard = { name: string; bytes: number; modified: string }

export function oldShards(): Promise<{ files: OldShard[] }> {
  return request('/api/dialogue/old-shards')
}

/// Removes those of `files` that are still old shard files exactly as they
/// were counted, and nothing else.
export function removeOldShards(files: OldShard[]): Promise<{ removed: number }> {
  return send('POST', '/api/dialogue/old-shards/remove', { files })
}

export async function importShard(file: File): Promise<ImportSummary> {
  return request(`/api/dialogue/import?name=${encodeURIComponent(file.name)}`, {
    method: 'POST',
    headers: { 'content-type': 'application/octet-stream' },
    body: file,
  })
}

// --- getting a file off this machine ---

/// What this machine does with a file tsuburu has just written.
///
/// `reveal` is a computer: the file is on a disk the reader can reach, so it
/// is shown where it is. `share` is a phone, where an app's own storage is
/// reachable by nothing else and the file has to be handed to the operating
/// system to go anywhere. A link with `download` on it is right for `reveal`
/// and silently does nothing for `share`, which is what this is here to say
/// before anything is offered.
export type HandoffMode = 'share' | 'reveal' | 'none'
export type HandoffState = { handoff: HandoffMode }

export function handoffState(): Promise<HandoffState> {
  return request('/api/handoff')
}

/// Hands bytes the page is holding to the operating system, under `name`.
///
/// For what the interface made rather than the server - a library backup is
/// packed here - so the server writes it and hands it over in one request.
export function handOverFile(name: string, body: BlobPart): Promise<HandoffState> {
  return request(`/api/handoff?name=${encodeURIComponent(name)}`, {
    method: 'POST',
    headers: { 'content-type': 'application/octet-stream' },
    body: new Blob([body]),
  })
}

// --- metadata snapshot ---

export type MetaStatus = { available: boolean; works?: number }

export function metaStatus(): Promise<MetaStatus> {
  return request('/api/meta/status')
}

export function metaSearch(
  params: { q: string; language?: string; kind?: string; offset: number; limit: number },
  signal?: AbortSignal,
): Promise<{ total: number; ids: number[] }> {
  const search = new URLSearchParams({
    q: params.q,
    offset: String(params.offset),
    limit: String(params.limit),
  })
  if (params.language && params.language !== 'all') search.set('language', params.language)
  if (params.kind && params.kind !== 'all') search.set('kind', params.kind)
  return request(`/api/meta/search?${search}`, { signal })
}

export type ImportProgress = {
  running: boolean
  directory: string
  chunks_total: number
  works_seen: number
  added: number
  skipped: number
  error: string | null
}

export function importArtifact(dir: string): Promise<ImportProgress> {
  return send('POST', '/api/dialogue/import-artifact', { dir })
}

export type SimilarHit = { gallery_id: number; page: number; score: number; snippet: string[] }

// --- downloads ---

export type DownloadItem = {
  id: number
  title: string | null
  language: string | null
  pages: number
  have: number
  bytes: number
  added_at: number
  complete: boolean
  /// The shelf the work is on. The library's to say, not the copy on disk's.
  folder?: string | null
  job: { running: boolean; wanted: number; fetched: number; failed: number; error: string | null }
}

export function downloads(): Promise<{ items: DownloadItem[]; bytes: number }> {
  return request('/api/downloads')
}

export type DownloadsFound = {
  /** The downloaded works that answer, in no particular order. */
  ids: number[]
  /** Downloads, store-wide, whose tags are not known: found by title and number only. */
  untagged: number
  /** Tags are being read in the background; asking again later answers more fully. */
  filling: boolean
}

/// Searches what is downloaded by title, number and tags, with the main
/// search's syntax. Answered from what the server has stored, never waiting
/// on hitomi.
///
/// Sent composed: the server lower-cases titles but does not normalise them,
/// and Hangul typed on some keyboards arrives decomposed.
export function findDownloads(q: string, signal?: AbortSignal): Promise<DownloadsFound> {
  const search = new URLSearchParams({ q: q.normalize('NFC') })
  return request(`/api/downloads/search?${search}`, { signal })
}

/// `null` for a work that was never downloaded.
export function downloadStatus(id: number): Promise<DownloadItem | null> {
  return request(`/api/downloads/${id}`)
}

export function startDownload(
  id: number,
  pages: number[] = [],
): Promise<{ id: number; wanted: number }> {
  return send('POST', `/api/downloads/${id}`, { pages })
}

export function removeDownload(id: number): Promise<{ removed: boolean }> {
  return send('DELETE', `/api/downloads/${id}`)
}

// --- artists ---

export type ArtistResponse = {
  name: string
  total: number
  ids: number[]
  following: boolean
  languages: [string, number][]
}

export function artist(
  name: string,
  offset = 0,
  limit = 25,
  language?: string,
): Promise<ArtistResponse> {
  return byName('artists', name, offset, limit, language)
}

/// A series reads the same way an artist does, and comes from the same kind
/// of list; only hitomi indexes them by name at all.
export function series(
  name: string,
  offset = 0,
  limit = 25,
  language?: string,
): Promise<ArtistResponse> {
  return byName('series', name, offset, limit, language)
}

function byName(
  where: 'artists' | 'series',
  name: string,
  offset: number,
  limit: number,
  language?: string,
): Promise<ArtistResponse> {
  const params = new URLSearchParams({ offset: String(offset), limit: String(limit) })
  if (language && language !== 'all') params.set('language', language)
  return request(`/api/${where}/${encodeURIComponent(name)}?${params}`)
}

export type FollowedArtist = { name: string; works: number; recent: number[] }

export function followedArtists(): Promise<FollowedArtist[]> {
  return request('/api/artists/following')
}

export function followArtist(name: string): Promise<{ following: boolean }> {
  return send('PUT', `/api/artists/${encodeURIComponent(name)}/follow`)
}

export function unfollowArtist(name: string): Promise<{ following: boolean }> {
  return send('DELETE', `/api/artists/${encodeURIComponent(name)}/follow`)
}

// --- phrase search over the embeddings ---

/// Whether a newer tsuburu has been published, and how far along becoming it
/// has got.
export type UpdateState = {
  /// `idle` is nothing asked yet, `current` asked and nothing newer,
  /// `check_failed` asked and no answer came back.
  state:
    | 'idle'
    | 'checking'
    | 'current'
    | 'check_failed'
    | 'found'
    | 'fetching'
    | 'ready'
    | 'failed'
    | 'blocked'
  /// Why a check got no answer: the releases could not be reached, answered
  /// with an error, or answered with something that is not a release.
  reason?: 'network' | 'refused' | 'unreadable'
  version?: string
  notes?: string
  done?: number
  total?: number
  error?: string
  here: string
  published: boolean
  /// What becoming the newer version means here: a computer is started again,
  /// a phone opens its installer. `container` in the container image, whose
  /// update button cannot work.
  platform: string
  /// Whether tsuburu asks for a newer version as it starts.
  check_at_start: boolean
}

export function updateState(): Promise<UpdateState> {
  return request('/api/update')
}

export function checkUpdate(): Promise<UpdateState> {
  return send('POST', '/api/update/check')
}

export function applyUpdate(): Promise<UpdateState> {
  return send('POST', '/api/update/apply')
}

/// Turns the check at start on or off; kept with the library.
export function setCheckAtStart(on: boolean): Promise<UpdateState> {
  return send('PUT', '/api/update/settings', { check_at_start: on })
}

/// Opens the phone's screen for allowing tsuburu to install applications,
/// which is where an update stops until the reader grants it.
export function allowInstalling(): Promise<UpdateState> {
  return send('POST', '/api/update/allow')
}

/// Whether Settings may offer to quit tsuburu. Only the desktop program on
/// this machine says yes: it has a console window to be started from again.
/// A phone, and a server reached over a network, say no.
export type QuitState = { available: boolean }

export function quitState(): Promise<QuitState> {
  return request('/api/quit')
}

/// Stops tsuburu the way ctrl+c does. The server answers before it stops,
/// with an empty 202, or a 403 where quitting is not offered.
export async function quit(): Promise<void> {
  let response: Response
  try {
    response = await fetch('/api/quit', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
    })
  } catch {
    throw new ApiError('network', 'could not reach the tsuburu server')
  }
  if (!response.ok) throw new ApiError('unsupported', `quitting was refused with ${response.status}`)
}

/// The model that turns a phrase into a vector: what it is doing, and whether
/// its weights are already on this machine.
export type ModelState = {
  state: 'off' | 'fetching' | 'starting' | 'ready' | 'failed'
  what?: string
  done?: number
  total?: number
  error?: string
  kept: boolean
  bytes: number
  /// Whether anybody publishes a model server for this machine. False on a
  /// phone, where the switch used to be offered and then fail on being used.
  supported: boolean
}

export function modelState(): Promise<ModelState> {
  return request('/api/model')
}

export function enableModel(): Promise<ModelState> {
  return send('POST', '/api/model/enable')
}

export function disableModel(): Promise<ModelState> {
  return send('POST', '/api/model/disable')
}

export type EmbedderSettings = { url: string; model: string }

export function getPack(): Promise<EmbedderSettings> {
  return request('/api/dialogue/pack')
}

export function setPack(settings: EmbedderSettings): Promise<EmbedderSettings> {
  return send('PUT', '/api/dialogue/pack', settings)
}

export type PackCheck = {
  ok: boolean
  cosine: number
  sample_gallery: number
  sample_page: number
  note: string
}

export function checkPack(): Promise<PackCheck> {
  return request('/api/dialogue/pack/check')
}

export function phraseScenes(q: string, limit = 25): Promise<SimilarHit[]> {
  return request(`/api/dialogue/phrase?${new URLSearchParams({ q, limit: String(limit) })}`)
}

// --- keywords, out of an imported graph.csv ---

export type Keyword = { word: string; score: number }

export function keywords(id: number): Promise<{ id: number; words: Keyword[] }> {
  return request(`/api/keywords/${id}`)
}

export type NearWork = { id: number; score: number; shared: string[] }

export function nearWorks(id: number, limit = 12): Promise<NearWork[]> {
  return request(`/api/keywords/${id}/near?limit=${limit}`)
}

export type KeywordSearch = {
  word: string
  works: { id: number; score: number }[]
  /** Set when the word was left out for being in this many works. */
  too_common?: number
}

export function keywordSearch(word: string, limit = 25): Promise<KeywordSearch> {
  const params = new URLSearchParams({ q: word, limit: String(limit) })
  return request(`/api/keywords/search?${params}`)
}

// --- what recognition has kept ---

export type Stored = {
  id: number
  pages: number
  lines: number
  bytes: number
  finished_at: number | null
  from_reading: boolean
  imported: boolean
}

/// A page of what is kept, with the works reading kept out of every share
/// that the list does not show: `unlisted` hold no text (queued or failed
/// ones included) and "Delete all of it" removes them; `withheld` are
/// withheld works with sweep or imported text, which stay.
export type StoredList = {
  items: Stored[]
  total: number
  bytes: number
  vectors: number
  unlisted: number
  withheld: number
}

export function stored(
  readingOnly = true,
  limit = 50,
): Promise<StoredList> {
  const params = new URLSearchParams({ reading_only: String(readingOnly), limit: String(limit) })
  return request(`/api/dialogue/stored?${params}`)
}

export function forget(id: number): Promise<{ removed: boolean }> {
  return send('DELETE', `/api/dialogue/stored/${id}`)
}

export function forgetRead(): Promise<{ removed: number }> {
  return send('DELETE', '/api/dialogue/stored')
}
