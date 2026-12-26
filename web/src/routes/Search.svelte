<script lang="ts">
  import * as api from '../lib/api'
  import { i18n, t, number } from '../lib/i18n.svelte'
  import {
    canPickOrder,
    defaultSearch,
    effectiveOrder,
    galleryNamed,
    swapped,
    toGallery,
    toSearch,
    type SearchState,
  } from '../lib/router'
  import { isOrder, remember as rememberSearch } from '../lib/preferences'
  import { library } from '../lib/library.svelte'
  import {
    forget as forgetResults,
    markScroll,
    recall,
    remember,
    type Anchor,
    type Place,
  } from '../lib/results.svelte'
  import { forget as forgetCards } from '../lib/cards.svelte'
  import { keepThisVisit } from '../lib/kept'
  import { keepScroll } from '../lib/keepScroll.svelte'
  import { heldCount, listArriving, noteCount, placeHeld, sectionsUndecided, type Arrival } from '../lib/place'
  import { MOST_PER_REQUEST } from '../lib/listings'
  import ErrorNote from '../lib/ErrorNote.svelte'
  import Card from '../lib/Card.svelte'
  import Grid from '../lib/Grid.svelte'
  import AppHeader from '../lib/AppHeader.svelte'
  import SearchBar from '../lib/SearchBar.svelte'
  import Terms from '../lib/Terms.svelte'
  import AllResults from '../lib/AllResults.svelte'
  import TypedText from '../lib/TypedText.svelte'
  import NothingFound, { unpickedSaid } from '../lib/NothingFound.svelte'
  import DialogueHitList from '../lib/DialogueHitList.svelte'
  import CorpusOffer from '../lib/CorpusOffer.svelte'
  import FirstRun from '../lib/FirstRun.svelte'
  import { endFirstRun } from '../lib/firstRun'
  import { remember as rememberQuery } from '../lib/recent'
  import { byTouch } from '../lib/reader.svelte'
  import { tick, untrack } from 'svelte'

  let { params }: { params: SearchState } = $props()

  const PAGE = 25
  /// The longest the restore waits on the statuses before it decides focus.
  /// With recognition on, the dialogue status asks hitomi for lists that may
  /// take up to about twenty seconds; a section they add after this lands
  /// like any other late section, and focus already given stays.
  const STATUS_HOLD_MS = 1500

  let ids = $state<number[]>([])
  let terms = $state<api.Term[]>([])
  let total = $state(0)
  let loading = $state(false)
  let error = $state<unknown>(null)
  let offset = $state(0)
  const meaningSearch = $derived(params.scope === 'dialogue' && params.mode === 'meaning')

  let hits = $state<api.DialogueHit[]>([])
  /// How far into the dialogue's total a reader can actually page.
  let reachable = $state(0)
  /// Whether the first screen's tags narrowed what is shown.
  let narrowed = $state(false)
  let controller: AbortController | null = null
  let localAvailable = $state(false)
  let dialogueAvailable = $state(false)
  /// Whether dialogue can be searched here at all, before anything is in it.
  let dialogueSupported = $state(false)
  /// Whether this device reads the pages it opens for their dialogue.
  let readsPages = $state(false)
  /// Whether the status has answered, or failed to, so the first-run strip
  /// knows what it says before it takes its place.
  let statusAnswered = $state(false)
  /// Whether this device can read pages for dialogue at all.
  let recognition = $state(true)
  /// Whether the status or a dialogue search has said how much is in the
  /// index, so the empty state is not drawn over one that has not answered.
  let dialogueKnown = $state(false)
  /// Whether the corpus offer beside an empty index is offering a fetch;
  /// unknown until it has asked.
  let corpusOffered = $state<boolean | undefined>(undefined)
  /// Set the first time a search here finds something, and kept for as long
  /// as the screen is open: the offer it brings stays one panel across
  /// searches rather than going and coming back with every query.
  let offerDue = $state(false)
  /// Whether the everywhere search found anything in any of its sections.
  let foundEverywhere = $state(false)
  /// How many works have been read, so a search that finds nothing can say
  /// how small the haystack was rather than implying the needle is not there.
  let readSoFar = $state(0)
  /// An everywhere search draws its sections from a child that fetches on
  /// mount, so the only way to make it ask again is to build it again.
  let generation = $state(0)

  /// Whether the statuses asked on the way in are still out.
  let statusesPending = $state(true)
  /// What the search across every source says while they are.
  let statusHold: Arrival | undefined

  function releaseStatusHold() {
    const hold = statusHold
    statusHold = undefined
    hold?.arrived()
  }

  // Once, on the way in: the favourites' own state is read on the way into
  // `load`, and answering would otherwise ask for everything here again.
  $effect(() => {
    untrack(() => {
      void library.load().catch(() => {})
      void Promise.allSettled([
        api.metaStatus().then((s) => (localAvailable = s.available)),
        readDialogueStatus(),
      ])
        // Once the sections they bring have started, so the wait goes on
        // into theirs.
        .then(() => tick())
        .finally(() => {
          statusesPending = false
          releaseStatusHold()
        })
    })
  })

  // Which sections the search across every source has is up to the two
  // statuses, so coming back to it the card waits for them as well as for
  // the sections: until both have answered, a section may still land above
  // it, or be the one it was opened from. Per entry, as the screen stays
  // mounted from one search to the next, and for so long only.
  $effect(() => {
    if (!sectioned || !statusesPending) return
    const hold = listArriving()
    // Past the cap too: a section still to come is not one that failed.
    const decided = sectionsUndecided()
    statusHold = hold
    const cap = setTimeout(releaseStatusHold, STATUS_HOLD_MS)
    return () => {
      clearTimeout(cap)
      decided()
      if (statusHold !== hold) return
      statusHold = undefined
      hold.left()
    }
  })

  async function readDialogueStatus() {
    try {
      const s = await api.dialogueStatus()
      const before = readSoFar
      readSoFar = s.counts?.done ?? 0
      dialogueSupported = s.supported
      dialogueAvailable = s.supported && readSoFar > 0
      recognition = s.recognition
      readsPages = s.recognition && (s.settings?.read_indexing ?? false)
      dialogueKnown = true
      if (readSoFar > before) searchAgainOverFilledIndex()
    } catch {
      // Without the status the dialogue scope stays hidden, and a dialogue
      // search reached by its address is asked anyway.
    } finally {
      statusAnswered = true
    }
  }

  /// A line that found nothing was looked for only in what was in the index
  /// then. The corpus comes in shard by shard, and the offer under it says so
  /// when the first works arrive and again when the fetch ends, so each time
  /// more has come in the line is looked for again: otherwise the count beside
  /// it would say the line is not in works it was never looked for in. A list
  /// that found something is left alone, as is one on its way. A meaning
  /// search looks through vectors, which the corpus does not bring, and its
  /// answer carries no count, so asking the model again would only cost a
  /// request.
  function searchAgainOverFilledIndex() {
    if (params.scope !== 'dialogue' || params.mode === 'meaning') return
    if (!params.query.trim() || total > 0 || loading) return
    void load(0)
  }

  /// A dialogue search answers with the index's size as well, which is
  /// newer than whatever the status said when the screen opened.
  function countedBySearch(counts: api.Counts) {
    readSoFar = counts.done
    dialogueSupported = true
    dialogueAvailable = readSoFar > 0
    dialogueKnown = true
  }

  /// Nothing to search in the dialogue yet: neither read nor fetched.
  const dialogueEmpty = $derived(
    params.scope === 'dialogue' && dialogueKnown && dialogueSupported && readSoFar === 0,
  )

  // The corpus may have come in since the screen opened - fetched from the
  // offer under a tag search - so turning to the dialogue asks again.
  let scopeBefore: SearchState['scope'] | undefined
  $effect(() => {
    const scope = params.scope
    if (scope === 'dialogue' && scopeBefore !== undefined && scopeBefore !== 'dialogue') {
      void readDialogueStatus()
    }
    scopeBefore = scope
  })

  $effect(() => {
    if (params.query.trim() && params.scope !== 'dialogue' && (sectioned ? foundEverywhere : total > 0)) {
      offerDue = true
    }
  })

  // A first search is what the first-run strip is there to get to.
  $effect(() => {
    if (params.query.trim()) endFirstRun()
  })

  // Every source at once needs something to look for; with an empty box the
  // tag index is the one that can still browse.
  const sectioned = $derived(params.scope === 'all' && params.query.trim().length > 0)

  // Whatever this screen is showing, so the search tab comes back to it from
  // any other tab rather than to an empty first screen. Not a number, which
  // this screen turns straight into the work it names: coming back to it
  // would open that work again.
  $effect(() => {
    if (galleryNamed(params.query) === null) keepThisVisit('tsuburu.lastSearch', toSearch(params))
  })

  // Every source at once is drawn by sections that fetch for themselves, so
  // it has no list of its own to put back. The page can still be put back
  // where it was, once the sections have come back.
  $effect(() => {
    if (sectioned) return keepScroll(`sections ${key}`, () => true)
  })

  // The same for a search arrived at by its own address, so a pasted
  // ...?q=777000777 opens the work rather than looking for the number.
  $effect(() => {
    const named = galleryNamed(params.query)
    if (named !== null) location.replace(toGallery(named))
  })

  /// The order this search is asked in, and whether the reader gets to pick.
  const order = $derived(effectiveOrder(params))
  const orderable = $derived(canPickOrder(params))

  /// What this particular search is, for remembering what it found.
  const key = $derived(
    [
      params.query,
      params.sort,
      params.language,
      params.kind,
      params.scope,
      params.mode,
      order,
      // The tags come back said in the interface language, so results found
      // in one are not the results of the other.
      i18n.locale,
    ].join(' '),
  )

  // 검색어나 정렬, 필터가 바뀌면 처음부터 다시 그린다.
  $effect(() => {
    const asked = key
    stopRestore?.()
    stopRestore = undefined
    // What was on its way is the search before's: an everywhere search
    // starts no load of its own that would stop it, and its card would wait
    // for it.
    controller?.abort()
    releaseRefills()
    ids = []
    terms = []
    hits = []
    total = 0
    reachable = 0
    narrowed = false
    offset = 0
    error = null
    foundEverywhere = false
    if (sectioned) return

    // Coming back from a work - or from the phone taking the window away and
    // building it again - the same question has the same answer, and it was
    // left somewhere particular on the page.
    const before = recall(asked)
    if (before && (before.ids.length > 0 || before.hits.length > 0)) {
      ids = before.ids
      terms = before.terms
      hits = before.hits
      total = before.total
      offset = before.offset
      reachable = before.reachable
      narrowed = before.narrowed
      // Back along history, the entry puts its card back itself; one left
      // without a card on the screen leaves it to the search's own.
      if (!placeHeld()) stopRestore = restoreScroll(before)
      return
    }
    // What was written down carries the ids but not the passages a dialogue
    // search found: those are asked for again, and the store answers from its
    // own cache.
    if (before && params.scope === 'dialogue' && before.offset > 0) {
      void reload(before.offset, before)
      return
    }
    // Reloaded once the kept results had gone: as many as the history entry
    // says were loaded, so the opened card is there to go back to.
    const count = heldCount()
    if (count > PAGE && !meaningSearch) {
      void refill(count)
      return
    }

    // Local scope needs something to search for; hitomi scope can browse.
    if (params.scope === 'local' && !params.query && params.language === 'all' && params.kind === 'all') return
    if (params.scope === 'dialogue' && !params.query) return
    // Sent at once, status or no status: the search is local, and its answer
    // says whether the index is empty as well as what it found.
    void load(0)
  })

  /// Cancels the scroll restore that is still settling, if one is.
  let stopRestore: (() => void) | undefined

  // Whatever is still settling when this screen goes has to go with it.
  $effect(() => () => {
    stopRestore?.()
    stopRestore = undefined
  })

  /// Puts the page back where it was.
  ///
  /// Once is not enough: the cards below the fold have no height until they
  /// are drawn, and their covers arrive later still, so an early attempt runs
  /// out of page before it gets there. It keeps asking for a second while the
  /// page settles, and stops as soon as the reader takes over.
  function restoreScroll(want: Place): (() => void) | undefined {
    if (want.scrollY <= 0) return
    let settled = false
    const give = () => (settled = true)
    // Anything the reader does with the page is them saying where they want
    // to be, which is not this any more.
    addEventListener('wheel', give, { passive: true, once: true })
    addEventListener('touchstart', give, { passive: true, once: true })
    addEventListener('keydown', give, { once: true })

    const at = [0, 50, 150, 300, 500, 800, 1200]
    const timers = at.map((after) =>
      setTimeout(() => {
        if (!settled) settle(want)
      }, after),
    )
    const stop = () => {
      removeEventListener('wheel', give)
      removeEventListener('touchstart', give)
      removeEventListener('keydown', give)
      timers.forEach(clearTimeout)
    }
    const last = setTimeout(stop, 1400)
    // Handed back so leaving the screen cancels them. They used to outlive
    // it: tapping a result within the second put the gallery that replaced
    // this screen back to where the search had been scrolled to.
    return () => {
      clearTimeout(last)
      stop()
    }
  }

  /// One step back toward where the page was.
  ///
  /// The result that was at the top of the screen is put back where it sat,
  /// and the bare offset is only for when it cannot be found.
  function settle(want: Place) {
    const link = want.anchor && resultNamed(want.anchor.href)
    if (want.anchor && link) {
      const off = link.getBoundingClientRect().top - want.anchor.top
      if (Math.abs(off) > 8) scrollBy(0, off)
      return
    }
    if (Math.abs(window.scrollY - want.scrollY) > 8) scrollTo(0, want.scrollY)
  }

  const RESULT = 'main a[href^="#/g/"]'

  function resultNamed(href: string): HTMLElement | undefined {
    return [...document.querySelectorAll<HTMLElement>(RESULT)].find(
      (link) => link.getAttribute('href') === href,
    )
  }

  /// The first result still on screen, and where on it.
  function onScreen(): Anchor | undefined {
    for (const link of document.querySelectorAll<HTMLElement>(RESULT)) {
      const { top, bottom } = link.getBoundingClientRect()
      if (bottom > 0) return { href: link.getAttribute('href') ?? '', top }
    }
  }

  // Kept as it changes.
  $effect(() => {
    const asked = key
    if (sectioned || (ids.length === 0 && hits.length === 0)) return
    remember(asked, { ids, terms, hits, total, offset, reachable, narrowed, scrollY: 0 })
    // A refill on its way, or one that stopped partway, is not what the
    // reader had loaded; the entry keeps the count it is to be filled to.
    if (!error && !refilling) noteCount(shown())
  })

  // Where the page is, written down as it moves. Never read on the way out:
  // by the time this screen is torn down its list has left the page, and the
  // browser answers with a position clamped to whatever replaced it - the
  // top, nearly every time, which put a reader coming back from a work
  // somewhere they had never been.
  $effect(() => {
    const asked = key
    if (sectioned) return
    let place: Place | undefined
    let frame = 0
    let timer: ReturnType<typeof setTimeout> | undefined
    const onScroll = () => {
      frame ||= requestAnimationFrame(() => {
        frame = 0
        place = { scrollY: window.scrollY, anchor: onScreen() }
      })
      clearTimeout(timer)
      // On the disk as well, now rather than on the way out: a window the
      // phone takes away is never on its way out.
      timer = setTimeout(() => place && markScroll(asked, place), 300)
    }
    addEventListener('scroll', onScroll, { passive: true })
    return () => {
      cancelAnimationFrame(frame)
      clearTimeout(timer)
      removeEventListener('scroll', onScroll)
      if (place) markScroll(asked, place)
    }
  })

  /// Asks again for everything that had been loaded, in one go, and puts the
  /// page back where it was. For coming back to a list that was written down
  /// without the passages in it.
  async function reload(upTo: number, place: Place) {
    await refill(Math.max(PAGE, upTo))
    if (!placeHeld()) stopRestore = restoreScroll(place)
  }

  /// How many results are on the screen.
  function shown() {
    return params.scope === 'dialogue' ? hits.length : ids.length
  }

  /// Set while a refill runs.
  let refilling = false
  /// What the refills running said, so the screen going releases them: the
  /// next screen's focus waits for every list said to be arriving.
  const refillArrivals = new Set<Arrival>()
  function releaseRefills() {
    refillArrivals.forEach((arrival) => arrival.left())
    refillArrivals.clear()
  }
  $effect(() => releaseRefills)

  /// Asks for the first `count` results again, in as few answers as the
  /// server allows, going on from what a refill cut short had got. Stops when
  /// the search changes under it or an answer fails; what came stays.
  async function refill(count: number) {
    const asked = key
    const end = () => Math.min(count, params.scope === 'dialogue' ? reachable : total)
    const arrival = listArriving()
    refillArrivals.add(arrival)
    refilling = true
    error = null
    try {
      // Started from the screen's own effect, which must not come to depend
      // on the results it is filling.
      if (untrack(shown) === 0) await load(0, Math.min(count, MOST_PER_REQUEST))
      while (key === asked && !error && shown() < end()) {
        const before = shown()
        await load(offset, Math.min(count - before, MOST_PER_REQUEST))
        if (shown() === before) break
      }
    } finally {
      refilling = false
      refillArrivals.delete(arrival)
      arrival.arrived()
    }
    if (key === asked && !error) noteCount(untrack(shown))
  }

  /// After a failure: the rest of a refill when one was cut short, the first
  /// page otherwise.
  function retry() {
    const count = heldCount()
    if (count > PAGE && count > shown() && !meaningSearch) void refill(count)
    else void load(0)
  }

  async function load(from: number, want = PAGE) {
    controller?.abort()
    controller = new AbortController()
    loading = true
    error = null
    try {
      if (params.scope === 'dialogue' && params.mode === 'meaning') {
        // A phrase is turned into a vector by the model tsuburu runs, and the
        // answer is the passages nearest it - so it comes back whole, not in
        // pages.
        const found = await api.phraseScenes(params.query)
        hits = found.map((hit) => ({ ...hit, exact: false, also: [] }))
        total = hits.length
        return
      } else if (params.scope === 'dialogue') {
        const found = await api.dialogueSearch(params.query, from, want, order, controller.signal)
        countedBySearch(found.counts)
        hits = from === 0 ? found.hits : [...hits, ...found.hits]
        total = found.total
        reachable = found.reachable
        narrowed = found.narrowed
        offset = from + found.hits.length
        return
      }
      if (params.scope === 'local') {
        // The snapshot has no popularity data; results are newest first.
        const page = await api.metaSearch(
          { q: params.query, offset: from, limit: want, language: params.language, kind: params.kind },
          controller.signal,
        )
        total = page.total
        terms = []
        ids = from === 0 ? page.ids : joined(ids, page.ids)
        offset = from + page.ids.length
        return
      }
      const page = await api.search(
        {
          q: params.query,
          offset: from,
          limit: want,
          sort: params.sort,
          language: params.language,
          kind: params.kind,
        },
        order,
        controller.signal,
      )
      total = page.total
      terms = page.terms
      narrowed = page.narrowed
      ids = from === 0 ? page.ids : joined(ids, page.ids)
      offset = from + page.ids.length
    } catch (cause) {
      if ((cause as Error).name !== 'AbortError') error = cause
    } finally {
      loading = false
    }
  }

  /// A page added to what is shown, without what is already there.
  ///
  /// The list can move between pages - hitomi is posted to all the time, and
  /// a program started again reads it afresh - and a work listed twice is
  /// not a repeat in a keyed list but an error that stops it drawing.
  function joined(shown: number[], more: number[]): number[] {
    const already = new Set(shown)
    return [...shown, ...more.filter((id) => !already.has(id))]
  }

  /// Asks hitomi the same question over again.
  ///
  /// Three caches sit between the reader and hitomi - the results on this
  /// page, the cards in this tab, the lists in the server - and together they
  /// are why paging is instant and why a screen left open is an hour out of
  /// date. A button rather than a timer: refetching under someone who is
  /// reading a list moves it.
  async function again() {
    forgetResults()
    forgetCards()
    try {
      await api.refresh()
    } catch {
      // The server not answering is the search's problem to report, not
      // this button's.
    }
    generation += 1
    if (sectioned) return
    await load(0)
    scrollTo(0, 0)
  }

  function go(changes: Partial<SearchState>) {
    const next = { ...params, ...changes }
    // A number or a hitomi address is the work itself, not something to look
    // for. Searching for it could only ever find nothing.
    const named = galleryNamed(next.query)
    const to = named === null ? toSearch(next) : toGallery(named)

    // Choosing a language or a kind says what to read from now on, not just
    // what to read now. Remembered *after* the address is built: an address
    // leaves out whatever matches the preference, so writing it first made
    // the new choice the thing being left out - the address came out
    // identical to the one already showing, nothing navigated, and the
    // change only appeared after going to another screen and back.
    if (changes.language !== undefined || changes.kind !== undefined || changes.order !== undefined) {
      rememberSearch({ language: changes.language, kind: changes.kind, order: changes.order })
    }
    location.hash = to
  }

  const hasMore = $derived(
    params.scope === 'dialogue' ? hits.length < reachable : ids.length < total,
  )
  /// Said when there are more than paging can reach: the phrase is the thing
  /// to change, not the page.
  const beyondPaging = $derived(
    params.scope === 'dialogue' && hits.length >= reachable && total > reachable,
  )
  const filtering = $derived(
    params.language !== defaultSearch.language || params.kind !== defaultSearch.kind,
  )
  /// What the results add up to, as one sentence - which is also what is
  /// read out when they change. A search that found nothing starts with the
  /// query it names, kept apart so it is marked up as typed text; `said` is
  /// the rest of the sentence.
  const counted = $derived.by((): { query?: string; said: string } => {
    // Said by the heading below as well; this is what is read out.
    if (dialogueEmpty) return { said: t('search.dialogueEmptyTitle') }
    if (total > 0) {
      const said = [t('search.results', { n: number(total) })]
      if (params.scope === 'local') said.push(t('search.fromSnapshot'))
      if (narrowed) said.push(t('search.narrowed'))
      else if (!params.query && !filtering) said.push(t('search.browsingAll'))
      return { said: said.join(' · ') }
    }
    if (loading || error) return { said: '' }
    const query = params.query || undefined
    const nothing = query ? '' : t('search.noResults')
    // The dialogue is only as big as what has been read, and a reader who has
    // read forty works is not looking at a broken search.
    if (params.scope === 'dialogue') {
      return { query, said: [nothing, t('search.readSoFar', { n: number(readSoFar) })].join(' · ') }
    }
    // Said here rather than beside its link, so a filter the reader never set
    // is read out with the empty result it caused.
    const unpicked = unpickedSaid(params)
    return { query, said: unpicked ? `${nothing} ${unpicked}` : nothing }
  })

  let main = $state<HTMLElement>()

  /// Where focus goes after a first-run example: the results it brought.
  /// Not the search box, whose focus opens its suggestions over them and,
  /// after a tap, raises a phone's keyboard.
  async function focusResults() {
    await tick()
    // As the header's skip link does: focusable for this, not in the tab order.
    main?.setAttribute('tabindex', '-1')
    main?.focus()
  }

  /// Where focus goes when the strip is closed: the box it was there to get
  /// someone typing into, where typing is done with keys rather than a
  /// keyboard that would cover half the screen.
  async function focusAfterClose() {
    if (byTouch.is) return focusResults()
    await tick()
    document.querySelector<HTMLInputElement>('search input')?.focus()
  }

  /// A first-run example, searched as if it had been typed.
  function pick(query: string) {
    rememberQuery(query)
    go({ query })
    void focusResults()
  }

  function pickOrder(event: Event) {
    const picked = (event.currentTarget as HTMLSelectElement).value
    if (isOrder(picked)) go({ order: picked })
  }

  // 결과가 좁은데 인기순이면 목록을 크게 훑어야 한다(스펙 3.2절).
  const slowSort = $derived(loading && params.sort !== 'date' && total > 0 && total < 500)
</script>

{#snippet orderControl()}
  {#if orderable}
    <label class="order">
      <span class="whole-words">{t('search.order')}</span>
      <select value={order} onchange={pickOrder}>
        <option value="default">
          {params.scope === 'dialogue'
            ? t('search.orderBestMatch')
            : params.scope === 'hitomi'
              ? t('search.orderNewest')
              : t('search.orderUsual')}
        </option>
        <option value="asc">{t('sort.idAsc')}</option>
      </select>
    </label>
  {/if}
{/snippet}

<AppHeader active="search" />
<SearchBar
  {params}
  onchange={go}
  onreload={again}
  reloading={loading}
  {localAvailable}
  {dialogueSupported}
/>

<main bind:this={main}>
  <h1 class="sr-only">{t('nav.search')}</h1>

  {#if !params.query.trim() && params.scope !== 'dialogue'}
    <FirstRun onpick={pick} onclose={focusAfterClose} {readsPages} pagesKnown={statusAnswered} />
  {/if}
  <!-- Asked once a search has shown what the app does, rather than before
       the reader has seen anything: the question is asked once. -->
  {#if offerDue && params.scope !== 'dialogue'}
    <CorpusOffer ask onready={readDialogueStatus} />
  {/if}
  {#if error}
    <!-- A phrase goes to an embedding server, never to hitomi. -->
    <ErrorNote
      {error}
      onretry={retry}
      unreached={meaningSearch ? 'error.embedderNetwork' : undefined}
    />
  {/if}

  {#if sectioned}
    {@render orderControl()}
    {#key generation}
      <AllResults {params} {order} {localAvailable} {dialogueAvailable} onfound={() => (foundEverywhere = true)} />
    {/key}
  {:else}
  <Terms {terms} onpick={(from, to) => go({ query: swapped(params.query, from, to) })} />

  <!-- One paragraph, always in the page: a live region has to be there
       before its text changes, or the change is not announced. Submitting a
       search swapped the whole grid in silence. -->
  <div class="above">
    <p class="count" class:quiet={!counted.query && !counted.said} class:sr-only={dialogueEmpty} role="status">
      {#if counted.query}<TypedText key="search.noResultsFor" name="query" text={counted.query} />{/if}{counted.said}
    </p>
    {#if !dialogueEmpty}{@render orderControl()}{/if}
  </div>

  {#if params.scope !== 'dialogue' && !loading && !error && total === 0}
    <NothingFound {params} {terms} />
  {/if}

  {#if slowSort}
    <p class="count">{t('search.slowSort')}</p>
  {/if}

  {#if dialogueEmpty}
    <!-- In place of an empty result: an empty index is not a search that
         found nothing, and the way to fill it is right here. -->
    <section class="empty" aria-labelledby="dialogue-empty">
      <h2 id="dialogue-empty">{t('search.dialogueEmptyTitle')}</h2>
      <p>{t('search.dialogueEmpty')}</p>
      {#if !recognition && corpusOffered !== undefined}
        <p>{corpusOffered ? t('dialogue.unsupportedPlain') : t('search.dialogueNoCorpus')}</p>
      {/if}
    </section>
  {/if}
  {#if params.scope === 'dialogue'}
    <!-- Where it is worth the most: the results are thin, or there are none,
         because the corpus is not in yet. One offer either way, so learning
         the index is empty does not build it again. -->
    <CorpusOffer onready={readDialogueStatus} bind:offering={corpusOffered} />
    {#if !dialogueEmpty}
      {#key key}
        <DialogueHitList {hits} />
      {/key}
      {#if beyondPaging}
        <p class="count">{t('search.beyondPaging', { n: number(reachable), total: number(total) })}</p>
      {/if}
    {/if}
  {:else}
    <Grid>
      {#each ids as id (id)}
        <Card {id} />
      {/each}
    </Grid>
  {/if}

  {#if loading}
    <p class="count">{t('common.loading')}</p>
  {/if}

  {#if hasMore && !loading}
    <button class="more" onclick={() => load(offset)}>{t('common.loadMore')}</button>
  {/if}
  {/if}
</main>

<style>
  main {
    max-width: var(--page);
    margin-inline: auto;
    padding: 1rem var(--gutter);
  }

  .count {
    color: var(--muted);
    margin: 0 0 1rem;
    /* A flex item is as wide as its longest unbreakable run, and a long
       unspaced Hangul query keeps whole under keep-all. */
    min-width: 0;
  }

  .above {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: space-between;
    gap: 0 1rem;
  }

  .order {
    display: flex;
    align-items: center;
    gap: 0.4rem;
    margin-bottom: 1rem;
    color: var(--muted);
    font-size: var(--text-md);
  }

  /* Still in the page so it can announce the next change; taking up none of
     it while it has nothing to say. */
  .count.quiet {
    margin: 0;
  }

  .more {
    margin: 1.5rem auto 0;
    display: block;
  }

  .empty {
    margin: 0 0 1rem;
  }
  .empty h2 {
    margin: 0 0 0.35rem;
    font-size: var(--text-base);
  }
  .empty p {
    margin: 0 0 0.35rem;
    color: var(--muted);
    font-size: var(--text-md);
    max-width: 68ch;
    text-wrap: pretty;
  }
</style>
