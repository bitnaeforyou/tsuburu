<script lang="ts">
  import * as api from '../lib/api'
  import { t, number } from '../lib/i18n.svelte'
  import AppHeader from '../lib/AppHeader.svelte'
  import Card from '../lib/Card.svelte'
  import Grid from '../lib/Grid.svelte'
  import ErrorNote from '../lib/ErrorNote.svelte'
  import { preferred, remember } from '../lib/preferences'
  import { keepScroll } from '../lib/keepScroll.svelte'
  import { fillTo, keepListing, recallListing } from '../lib/listings'
  import { forgetCards, heldCount, listArriving, noteCount, type Arrival } from '../lib/place'
  import { untrack } from 'svelte'

  // A series lists the same way an artist does and comes from the same kind
  // of list; the only thing an artist has that a series does not is somebody
  // to follow.
  let { artist, namespace = 'artist' }: { artist: string; namespace?: 'artist' | 'series' } =
    $props()

  const PAGE = 25

  let info = $state<api.ArtistResponse | null>(null)
  let ids = $state<number[]>([])
  /// How far into the server's list the loaded works go. Repeats dropped
  /// from `ids` can put it ahead of their count.
  let offset = $state(0)
  // What the reader has been narrowing to everywhere else. Saying "Korean"
  // on the search screen and then getting every language back here was the
  // filter forgetting itself halfway through one train of thought.
  let language = $state(preferred.language)
  let loading = $state(false)
  let error = $state<unknown>(null)

  // Opening a work and coming back should land where the list was left. The
  // key is the artist, so two of them do not share a position.
  $effect(() => keepScroll(`${namespace}:${artist}`, () => ids.length > 0))

  const key = $derived(`${namespace}:${artist}:${language}`)
  /// Set while the reader picks another language, which is not the list the
  /// history entry was left on.
  let narrowing = false

  // Coming back from a work, the pages loaded before are still in this tab;
  // after a reload, the history entry says how many there were.
  $effect(() => {
    const listed = key
    untrack(() => {
      const before = recallListing(listed)
      if (before) {
        asked++
        narrowing = false
        loading = false
        error = null
        info = before.info
        ids = before.ids
        offset = before.offset
        return
      }
      ids = []
      offset = 0
      info = null
      // Narrowing to another language stays on the same entry, and starts
      // that list from its first page.
      const count = narrowing ? 0 : heldCount()
      narrowing = false
      void (count > PAGE ? refill(count) : load(0))
    })
  })

  $effect(() => {
    const listed = key
    if (!info || ids.length === 0) return
    keepListing(listed, { info, ids, offset })
    // A refill on its way, or one that stopped partway, is not what the
    // reader had loaded; the entry keeps the count it is to be filled to.
    if (!error && !refilling()) noteCount(ids.length)
  })

  /// Which fetch the refill running is, if any: a refill that was replaced
  /// ends after the one that replaced it has started.
  let refillAsked = 0
  const refilling = () => refillAsked !== 0 && refillAsked === asked
  /// What the refills running said, so the screen going releases them: the
  /// next screen's focus waits for every list said to be arriving.
  const refillArrivals = new Set<Arrival>()
  $effect(() => () => {
    refillArrivals.forEach((arrival) => arrival.left())
    refillArrivals.clear()
  })

  /// Asks again for as many works as were loaded before the reload, going on
  /// from what a refill that failed partway had got.
  async function refill(count: number) {
    const mine = ++asked
    loading = true
    error = null
    const arrival = listArriving()
    refillArrivals.add(arrival)
    refillAsked = mine
    try {
      const page = (from: number, limit: number) =>
        namespace === 'series'
          ? api.series(artist, from, limit, language)
          : api.artist(artist, from, limit, language)
      const partial = info && ids.length > 0 ? { info, ids, offset } : undefined
      const found = await fillTo(count, page, partial)
      if (mine !== asked) return
      info = found.info
      ids = found.ids
      offset = found.offset
      if (found.failure !== undefined) error = found.failure
    } catch (cause) {
      if (mine === asked) error = cause
    } finally {
      if (refillAsked === mine) refillAsked = 0
      refillArrivals.delete(arrival)
      arrival.arrived()
      if (mine === asked) loading = false
    }
  }

  /// After a failure: the rest of a refill when one was cut short, the first
  /// page otherwise.
  function retry() {
    const count = heldCount()
    if (count > PAGE && count > ids.length) void refill(count)
    else void load(0)
  }

  /// Which fetch is the current one. This screen is reused from one artist
  /// to the next, so a slow answer for the one you left must not land on the
  /// one you opened.
  let asked = 0

  async function load(from: number) {
    const mine = ++asked
    loading = true
    error = null
    try {
      const page =
        namespace === 'series'
          ? await api.series(artist, from, PAGE, language)
          : await api.artist(artist, from, PAGE, language)
      if (mine !== asked) return
      info = page
      ids = from === 0 ? page.ids : [...ids, ...page.ids]
      offset = from + page.ids.length
    } catch (cause) {
      if (mine === asked) error = cause
    } finally {
      if (mine === asked) loading = false
    }
  }

  /// Narrowing here says what to read from now on, the way it does on the
  /// search screen - one filter, not one per screen.
  function narrow(chosen: string) {
    narrowing = chosen !== language
    // The card the place was kept by is from the list being left.
    if (narrowing) forgetCards()
    language = chosen
    remember({ language: chosen })
  }

  async function toggleFollow() {
    if (!info) return
    try {
      const r = info.following
        ? await api.unfollowArtist(info.name)
        : await api.followArtist(info.name)
      info = { ...info, following: r.following }
    } catch (cause) {
      error = cause
    }
  }

  /// An artist who has never been translated into what the reader reads, who
  /// would otherwise be an empty page with a filter they did not set here.
  $effect(() => {
    if (!info || info.total > 0 || language === 'all') return
    if (info.languages.length) language = 'all'
  })

  const hasMore = $derived(info !== null && ids.length < info.total)
</script>

<AppHeader active="search" />

<main>
  <header class="artist">
    <div>
      <h1>{artist}</h1>
      {#if info}
        <p class="muted whole-words">
          {t('artist.works', { n: number(info.total) })}
          {#if info.languages.length}
            &middot; {info.languages.map(([l, n]) => `${l} ${n}`).join(' · ')}
          {/if}
        </p>
      {/if}
    </div>
    {#if info && namespace === 'artist'}
      <button class:on={info.following} aria-pressed={info.following} onclick={toggleFollow}>
        {info.following ? `★ ${t('artist.following')}` : `☆ ${t('artist.follow')}`}
      </button>
    {/if}
  </header>

  <label class="filter">
    {t('search.language')}
    <select value={language} onchange={(e) => narrow(e.currentTarget.value)}>
      <option value="all">{t('lang.all')}</option>
      {#each info?.languages ?? [] as [name, count] (name)}
        <option value={name}>{name} ({count})</option>
      {/each}
    </select>
  </label>

  {#if error}
    <ErrorNote {error} onretry={retry} />
  {/if}

  <Grid>
    {#each ids as id (id)}
      <Card {id} />
    {/each}
  </Grid>

  {#if loading}
    <p class="muted">{t('common.loading')}</p>
  {:else if ids.length === 0 && !error}
    <p class="muted">{t('artist.empty')}</p>
  {/if}

  {#if hasMore && !loading}
    <button class="more" onclick={() => load(offset)}>{t('common.loadMore')}</button>
  {/if}
</main>

<style>
  main {
    max-width: var(--page);
    margin-inline: auto;
    padding: 1rem var(--gutter);
  }
  .artist {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 1rem;
    margin-bottom: 0.5rem;
  }
  h1 {
    margin: 0;
  }
  .muted {
    color: var(--muted);
    margin: 0.25rem 0 0;
  }
  button.on {
    color: var(--accent);
    border-color: var(--accent);
  }
  .filter {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    color: var(--muted);
    font-size: var(--text-md);
    margin-bottom: 1rem;
  }
  select {
    font: inherit;
    color: var(--text);
    background-color: var(--bg);
    border: 1px solid var(--edge);
    border-radius: var(--radius);
    padding: 0.25rem var(--select-arrow-room) 0.25rem 0.4rem;
  }
  .more {
    margin: 1.5rem auto 0;
    display: block;
  }

  /* Opening a select smaller than 16px zooms iOS Safari into the page. */
  @media (max-width: 640px) {
    .filter select {
      font-size: var(--text-base);
    }
  }
</style>
