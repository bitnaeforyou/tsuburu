<script lang="ts" module>
  /// Warned once per document, as the lists' place keeping does: a refused
  /// write is not worth a warning per page.
  let addressWarned = false
</script>

<script lang="ts">
  import * as api from '../lib/api'
  import { keptThisVisit } from '../lib/kept'
  import { settling } from '../lib/settle'
  import { untrack } from 'svelte'
  import { contentTag, i18n, kindName, languageName, t, number } from '../lib/i18n.svelte'
  import ErrorNote from '../lib/ErrorNote.svelte'
  import { keepMarking, overflows } from '../lib/layoutMark'
  import { downloaded, library, read as readSoFar } from '../lib/library.svelte'
  import { parse, toArtist, toGallery, toKeyword, toSearch, toSeries, toTerm } from '../lib/router'
  import { split as splitTag } from '../lib/tags'
  import Card from '../lib/Card.svelte'
  import CopyNumber from '../lib/CopyNumber.svelte'
  import Grid from '../lib/Grid.svelte'
  import LocalePicker from '../lib/LocalePicker.svelte'
  import ReaderView from '../lib/ReaderView.svelte'
  import ReaderBar from '../lib/ReaderBar.svelte'
  import PageGrid from '../lib/PageGrid.svelte'
  import ReadHint from '../lib/ReadHint.svelte'
  import { byTouch, reader, thumbnailOf } from '../lib/reader.svelte'

  let { id, startPage = null }: { id: number; startPage?: number | null } = $props()

  /** 진행 상황을 쓰기 전에 기다리는 시간. 페이지마다 쓰면 디스크가 시끄럽다. */
  const SAVE_DELAY = 1000
  /// How long the page on screen stays put before the address takes it.
  const ADDRESS_DELAY = 400
  /// The longest the address falls behind while the pages keep turning: a
  /// held arrow key or a long scrub still writes this often, at most fifteen
  /// writes in Safari's thirty seconds.
  const ADDRESS_MAX_WAIT = 2000

  let bar = $state<HTMLElement>()
  let counter = $state<HTMLElement>()
  // At 320px under 200% text zoom, with every button at its floor and the
  // title at no width, a four-digit counter on both sides still overflowed
  // the bar by about 10px. Only then does it drop to the smaller size.
  $effect(() => {
    const header = bar
    if (header && counter) return keepMarking([header, counter], counter, 'tight', () => overflows(header))
  })

  /// A page in the address means reading; without one this is the work itself,
  /// which is what you want when you have just found it and are deciding.
  const reading = $derived(startPage !== null)

  let loaded = $state<api.Gallery | null>(null)
  /// The work this address asks for, and only that one. Fetching never blanks
  /// what is on screen; a result for another id simply is not this screen's.
  const gallery = $derived(loaded?.id === id ? loaded : null)
  let error = $state<unknown>(null)
  let current = $state(0)
  /// How far the work was read before, from the history. Null until asked.
  let lastPage = $state<number | null>(null)
  let keywords = $state<api.Keyword[]>([])
  let near = $state<api.NearWork[]>([])
  let download = $state<api.DownloadItem | null>(null)
  let downloadError = $state<string | null>(null)
  let bare = $state(false)
  let picking = $state(false)
  /// The cover, at the size it was drawn. Tapping it used to start reading,
  /// which is what the button beside it is for - and left no way to simply
  /// look at the picture.
  let showingCover = $state(false)



  const favorited = $derived(library.has(id))
  const paged = $derived(reader.settings.layout !== 'scroll')

  // Scrolling has no middle to tap, so there would be no way back out of
  // `bare` there; the chrome gets out of the way by itself instead.
  $effect(() => {
    if (!paged) bare = false
  })

  /// Whether the bars are out of the way while scrolling down.
  ///
  /// A scrolling reader kept the header and the controls pinned to the top
  /// for the whole work, which on a phone is a third of the window spent
  /// saying what you are already looking at. They go as you read down and
  /// come back the moment you go up - no tap target to find, and nothing to
  /// get stuck in.
  let tucked = $state(false)

  $effect(() => {
    if (paged || !reading) {
      tucked = false
      return
    }
    let last = scrollY
    const onScroll = () => {
      const y = scrollY
      // A drift of a few pixels is not a decision, and the top of a work is
      // where its title belongs.
      if (y < 96) tucked = false
      else if (y - last > 8) tucked = true
      else if (last - y > 8) tucked = false
      last = y
    }
    addEventListener('scroll', onScroll, { passive: true })
    return () => removeEventListener('scroll', onScroll)
  })

  // Favorites belong to every screen rather than to this work. Loading them
  // here put them in the same effect as the gallery, so the moment they
  // arrived it ran again and started a second fetch on top of the first.
  $effect(() => {
    void library.load().catch(() => {})
  })

  /// Which fetch is the current one. An older one that comes back late must
  /// not put its answer on the screen, and must not take it off either.
  let asked = 0
  /// The same, for what is optional beside the work: they are asked for
  /// separately, so they are counted separately.
  let wanted = 0

  // A work opens at its top. Moving to it only changes the address, so the
  // page kept the place the list had been scrolled to - and this screen is
  // long, with every page of the work below the cover, so a reader coming
  // from far down a list landed among the last of them. Only the work, not
  // the language, which changes nothing about where one is; a page asked
  // for by name is the reader's to scroll to.
  $effect(() => {
    void id
    if (untrack(() => startPage) === null) scrollTo(0, 0)
  })

  $effect(() => {
    // Both are read here, so that arriving at another work - or at another page
    // of this one - starts again instead of leaving the last one on screen.
    void id
    void startPage
    // The tags come back said in the interface language, so the work on
    // screen is the right work but the wrong words once it changes.
    void load(i18n.locale)
  })

  // The bar has to keep moving while pages arrive, and stop when they stop.
  $effect(() => {
    if (!gallery) return
    void refreshDownload()
    const timer = setInterval(() => {
      if (download?.job.running) void refreshDownload()
    }, 1500)
    return () => clearInterval(timer)
  })

  async function refreshDownload() {
    try {
      download = await api.downloadStatus(id)
    } catch {
      // Whatever the downloads cannot say, this page can still be read.
      download = null
    }
    // Never downloaded is nothing to show, and nothing for the covers to
    // mark either, if they thought otherwise.
    if (download) downloaded.note(download)
    else downloaded.forget(id)
  }

  async function keepWork() {
    downloadError = null
    try {
      await api.startDownload(id)
      await refreshDownload()
    } catch (cause) {
      downloadError = cause instanceof Error ? cause.message : String(cause)
    }
  }

  async function keepPage(page: number) {
    downloadError = null
    try {
      await api.startDownload(id, [page])
      await refreshDownload()
    } catch (cause) {
      downloadError = cause instanceof Error ? cause.message : String(cause)
    }
  }

  // Keywords come from an optional import; their absence is not an error.
  //
  // Counted like the work itself: this screen is reused from one work to the
  // next, so an answer for the one you just left would otherwise land on the
  // one you just opened.
  $effect(() => {
    const mine = ++wanted
    keywords = []
    near = []
    void api
      .keywords(id)
      .then((found) => {
        if (mine === wanted) keywords = found.words.slice(0, 12)
      })
      .catch(() => {})
    void api
      .nearWorks(id, 12)
      .then((found) => {
        if (mine === wanted) near = found
      })
      .catch(() => {})
  })

  /// The language the work on screen was fetched in, so a change of it is
  /// not mistaken for "already have this one".
  let said = $state<string | null>(null)

  async function load(lang: string) {
    const mine = ++asked
    // Read without being watched: an effect that depends on what it is about
    // to replace runs again in the middle of its own work.
    const have = untrack(() => loaded)
    const spoken = untrack(() => said)
    // Only the page changed: the work on screen is already the right one, and
    // refetching it would arrive at the same place a second later.
    if (have?.id === id && spoken === lang) {
      if (startPage !== null) current = clamp(startPage)
      return
    }

    error = null
    // A page number belongs to the work it was read in, not to the next one.
    current = 0
    lastPage = null
    let found: api.Gallery
    try {
      found = await api.gallery(id)
      said = lang
    } catch (cause) {
      if (mine === asked) error = cause
      return
    }
    if (mine !== asked) return
    loaded = found
    if (startPage !== null) current = clamp(startPage)

    try {
      const { items } = await api.history()
      if (mine !== asked) return
      const previous = items.find((item) => item.id === id)
      if (previous && previous.last_page > 0) lastPage = previous.last_page
    } catch {
      // 기록을 못 읽어도 읽기는 계속된다.
    }
  }

  function clamp(page: number): number {
    const count = gallery?.pages.length ?? 0
    return Math.min(Math.max(page, 0), Math.max(count - 1, 0))
  }

  function summary(): Omit<api.Summary, 'id'> {
    const cover = gallery?.pages[0]
    return {
      title: gallery?.title ?? null,
      language: gallery?.language ?? null,
      kind: gallery?.kind ?? null,
      pages: gallery?.pages.length ?? 0,
      thumbnail_hash: cover?.src.replace(/^\/img\/|\.(avif|webp)$/g, '') ?? null,
      wide: cover ? cover.width > cover.height : false,
    }
  }

  // 진행 상황 저장. 페이지를 넘길 때마다 쓰지 않고 잠잠해지면 한 번 쓴다.
  //
  // The same request is what tells the server the work was read, so it keeps
  // it out of what the reader shares. It goes also when the library could
  // not be opened, and at once when the reader leaves reading or the page
  // before the quiet second is up: a quick look must not go unsaid.
  const saving = settling(SAVE_DELAY)

  $effect(() => {
    const page = current
    if (!gallery || !reading) return
    const work = id
    const pages = gallery.pages.length
    const about = summary()
    saving.later(() => {
      void api
        .recordProgress(work, page, about)
        .then(() => readSoFar.note(work, page, pages))
        .catch(() => {})
    })
  })

  // The reader's address keeps the page on screen, without a history entry of
  // its own. Coming back to the reader through history (Back after the info
  // button, the iPhone's edge swipe forward) opens the address's page, and the
  // save above would otherwise put the page reading started at over the one
  // it reached.
  //
  // Written once the page has stayed put, not per page: dragging the scrubber
  // or flicking through a long work turns dozens of pages a second, and Safari
  // refuses more than about a hundred history writes in thirty seconds, a
  // budget the lists' own place keeping draws on too. A burst that goes on
  // still writes every two seconds, so a browser Back in the middle of one
  // leaves the address at most that far behind.
  const addressing = settling(ADDRESS_DELAY, { maxWait: ADDRESS_MAX_WAIT })

  $effect(() => {
    const page = current
    if (!gallery || !reading) return
    const work = id
    addressing.later(() => showPage(work, page))
  })

  function showPage(work: number, page: number) {
    // Checked when written, not when asked: by then the address may be
    // another entry's, and a write would land on it.
    const shown = parse(location.hash)
    if (shown.name !== 'gallery' || shown.id !== work || shown.page === null || shown.page === page) return
    try {
      history.replaceState(history.state, '', toGallery(work, page))
    } catch (cause) {
      // Safari throws once the writes come too fast, until its thirty-second
      // window ends. The write is not tried again, so the address stays
      // behind until the next page turn.
      if (!addressWarned) console.warn('the page reached could not be kept in the address:', cause)
      addressWarned = true
    }
  }

  $effect(() => {
    if (!reading) return
    void id
    const leave = () => {
      addressing.now()
      saving.now()
    }
    // A phone shell put away and then ended may send no pagehide; being
    // hidden is the last thing the page is sure to hear.
    const hidden = () => {
      if (document.visibilityState === 'hidden') leave()
    }
    addEventListener('pagehide', leave)
    document.addEventListener('visibilitychange', hidden)
    return () => {
      removeEventListener('pagehide', leave)
      document.removeEventListener('visibilitychange', hidden)
      leave()
    }
  })

  // 갤러리 URL로 바로 들어오면 돌아갈 히스토리가 없다. 그럴 때는 마지막
  // 검색으로, 그것도 없으면 검색 화면으로 보낸다.
  function back() {
    // The address takes the page reached before the history moves on from it.
    addressing.now()
    if (history.length > 1) {
      history.back()
      return
    }
    location.hash = keptThisVisit('tsuburu.lastSearch') ?? toSearch()
  }

  function showInfo() {
    addressing.now()
    location.hash = toGallery(id)
  }

  /// Opening the reader is a step of its own, so closing it comes back here
  /// rather than throwing you out of the work altogether.
  function read(page: number) {
    location.hash = toGallery(id, clamp(page))
  }

  const kindOf = (kind: string | null) => (kind ? kindName(kind) : null)
</script>

<header bind:this={bar} class:bare class:tucked class:reading>
  <button onclick={back} title={t('gallery.back')}>&larr; <span class="word">{t('gallery.back')}</span></button>
  {#if reading}
    <!-- While the pages have the screen, the bar is the only thing left
         saying which work they belong to. -->
    <h1 class="content-lang" lang={contentTag(gallery?.title, gallery?.language)}>{gallery?.title ?? `#${id}`}</h1>
  {:else}
    <span class="rest"></span>
  {/if}
  {#if gallery && !library.unavailable}
    <button
      class="star"
      class:on={favorited}
      onclick={() => library.toggle(id, summary())}
      aria-pressed={favorited}
      title={favorited ? t('gallery.saved') : t('gallery.save')}
    >
      {favorited ? '★' : '☆'} <span class="word">{favorited ? t('gallery.saved') : t('gallery.save')}</span>
    </button>
  {/if}
  {#if gallery && reading}
    <button class="info" onclick={showInfo} title={t('gallery.info')}><span class="label">{t('gallery.info')}</span></button>
    <span bind:this={counter} class="counter">{current + 1} / {gallery.pages.length}</span>
  {/if}
  <LocalePicker />
</header>

<main class:bare class:reading>
  {#if error}
    <ErrorNote {error} onretry={() => load(i18n.locale)} />
  {:else if !gallery}
    <p class="status">{t('common.loading')}</p>
  {:else if reading}
    <!-- Turning pages is a screenful at a time, so the controls, the pages and
         the hint share the window and everything else waits below it. -->
    <div class="screen" class:paged class:bare>
      {#if !bare}
        <ReaderBar
          count={gallery.pages.length}
          bind:current
          {tucked}
          onpages={() => (picking = true)}
        />
      {/if}
      <ReaderView
        pages={gallery.pages}
        bind:current
        onback={() => (bare ? (bare = false) : back())}
        onchrome={() => (bare = !bare)}
        onpages={() => (picking = true)}
      />
      <!-- Telling a phone about Esc and the arrow keys is noise. -->
      {#if !bare}
        <p class="hint">{byTouch.is ? t('reader.hintTouch') : t('reader.hintPaged')}</p>
      {/if}
      <!-- Outside the chrome that comes and goes, so a tap in the middle
           of the page does not ask again whether to say it. -->
      <ReadHint />
    </div>
  {:else}
    <!-- The work before the pages: what it is, who made it, and whether you
         have been here before. -->
    <section class="work">
      {#if gallery.pages[0]}
        <button
          class="cover"
          onclick={() => (showingCover = true)}
          aria-label={t('gallery.cover')}
          title={t('gallery.cover')}
        >
          <img src={thumbnailOf(gallery.pages[0].src)} alt="" decoding="async" />
        </button>
      {/if}

      <div class="facts">
        <!-- The bar truncates a long title to one line; its own page is where
             a work gets to be called by its whole name. -->
        <h1 class="title content-lang" lang={contentTag(gallery.title, gallery.language)}>{gallery.title ?? `#${id}`}</h1>
        {#if gallery.japanese_title && gallery.japanese_title !== gallery.title}
          <p class="other content-lang" lang={contentTag(gallery.japanese_title, 'japanese')}>{gallery.japanese_title}</p>
        {/if}

        <p class="line whole-words">
          <!-- The number is the work's address on hitomi, and what someone
               pasting it into the search box is pasting - so pressing it
               copies it. -->
          <span class="id"><CopyNumber {id} label={`#${id}`} /></span>
          &middot; {t('common.pages', { n: number(gallery.pages.length) })}
          {#if gallery.language}&middot; {languageName(gallery.language)}{/if}
          {#if kindOf(gallery.kind)}&middot; {kindOf(gallery.kind)}{/if}
          {#if gallery.date}&middot; {gallery.date.slice(0, 10)}{/if}
        </p>

        <!-- Plenty of works carry a group and no artist at all, and those
             used to show nobody at all. A group and a character have no
             screen of their own; hitomi keeps a list per name and the search
             reads it, which is where these go. -->
        {#if gallery.artists.length || gallery.groups.length || gallery.series.length || gallery.characters.length}
          <!-- Not keyed by the name. These are said in the reader's language,
               and two the server keeps apart can be one word here; a key that
               repeats throws rather than drawing, which takes the whole work
               off the screen. Nothing here holds state worth keeping in
               place, so the position is key enough. -->
          <p class="credits">
            {#each gallery.artists as name}
              <a href={toArtist(name)}>{name}</a>
            {/each}
            {#each gallery.groups as name}
              <a href={toTerm('group', name)}>{name}</a>
            {/each}
            {#each gallery.series as name}
              <a class="series" href={toSeries(name)}>{name}</a>
            {/each}
            {#each gallery.characters as name}
              <a class="series" href={toTerm('character', name)}>{name}</a>
            {/each}
          </p>
        {/if}

        <!-- Beside the cover, where the decision to read is made. These used
             to sit under the page preview, which on a phone is a screen and a
             half of scrolling away. -->
        {#if gallery.tags.length}
          <ul class="tags">
            {#each gallery.tags as tag}
              {@const parsed = splitTag(tag)}
              <li class={parsed.who ?? 'plain'}>{parsed.word}</li>
            {/each}
          </ul>
        {/if}

        <div class="start">
          {#if lastPage !== null}
            <button class="primary" onclick={() => read(lastPage ?? 0)}>
              {t('gallery.resumeAt', { n: lastPage + 1 })}
            </button>
            <button onclick={() => read(0)}>{t('gallery.startOver')}</button>
          {:else}
            <button class="primary" onclick={() => read(0)}>{t('gallery.read')}</button>
          {/if}
        </div>

        <div class="keep">
          {#if download}
            <span class="muted">
              {t('gallery.onDisk', { have: download.have, pages: download.pages })}
              {#if download.job.running}&middot; {t('gallery.downloading')}{/if}
            </span>
          {/if}
          <button onclick={keepWork}>
            {download?.complete
              ? t('gallery.downloaded')
              : download
                ? t('gallery.getRest')
                : t('gallery.download')}
          </button>
          {#if downloadError}<span class="muted">{downloadError}</span>{/if}
        </div>
      </div>
    </section>

    <section class="preview">
      <h2>{t('gallery.preview', { n: gallery.pages.length })}</h2>
      <PageGrid
        inline
        pages={gallery.pages}
        current={lastPage ?? -1}
        onpick={(page) => read(page)}
      />
    </section>

    {#if keywords.length}
      <p class="keywords">
        <span class="muted">{t('keyword.title')}</span>
        {#each keywords as keyword (keyword.word)}
          <a class="content-lang" href={toKeyword(keyword.word)} lang={contentTag(keyword.word, gallery.language)}>{keyword.word}</a>
        {/each}
      </p>
    {/if}

    {#if near.length}
      <section class="near">
        <h2>{t('keyword.near')}</h2>
        <Grid>
          {#each near as other (other.id)}
            <div>
              <Card id={other.id} level={3} />
              <p class="shared content-lang" lang={contentTag(other.shared.join(' · '), gallery.language)}>{other.shared.join(' · ')}</p>
            </div>
          {/each}
        </Grid>
      </section>
    {/if}
  {/if}

  {#if gallery?.pages[0] && showingCover}
    <!-- The whole picture, not the three-by-four the card crops it to. -->
    <div
      class="lightbox"
      role="button"
      tabindex="0"
      aria-label={t('gallery.coverClose')}
      onclick={() => (showingCover = false)}
      onkeydown={(e) => {
        if (e.key === 'Escape' || e.key === 'Enter' || e.key === ' ') showingCover = false
      }}
    >
      <img src={gallery.pages[0].src} alt={gallery.title ?? `#${id}`} />
    </div>
  {/if}

  {#if gallery && picking}
    <PageGrid
      pages={gallery.pages}
      {current}
      onpick={(page) => {
        picking = false
        if (reading) current = page
        else read(page)
      }}
      onclose={() => (picking = false)}
    />
  {/if}
</main>

<style>
  header {
    position: sticky;
    top: 0;
    z-index: 2;
    display: flex;
    gap: 1rem;
    align-items: center;
    height: calc(var(--chrome) + var(--safe-top));
    padding: var(--safe-top) var(--gutter) 0;
    background: var(--bg);
    border-block-end: 1px solid var(--line);
  }
  header.bare {
    display: none;
  }
  /* Slid rather than removed: taking it out of the flow would pull the page
     up by its own height on every scroll. */
  header.tucked {
    transform: translateY(-100%);
  }
  @media (prefers-reduced-motion: no-preference) {
    header {
      transition: transform 160ms ease-out;
    }
  }

  /* A label on a bar, not the name of the page: it stays a step under the
     title the work carries on its own screen. */
  header h1 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 500;
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .rest {
    flex: 1;
  }

  /* The title is the one thing on the bar that can give up room; a control
     that shrank wrapped to two lines and stuck out above and below it. */
  header > button,
  .counter {
    flex-shrink: 0;
    white-space: nowrap;
  }
  /* When even a title of no width leaves too little room (a page count in
     the thousands at 320px, or a larger default font size), the info button
     is cut short next, its word ending in an ellipsis; its tooltip and its
     name keep the whole word. The word has a box of its own because the
     button is a flex container, and an ellipsis needs a block around the
     text. */
  header > button.info {
    flex-shrink: 1;
    min-inline-size: max(2.75rem, 44px);
    overflow: hidden;
  }
  header > button.info .label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  /* Touch targets of at least 44px at every width: a phone held sideways
     and a tablet are wider than the phone breakpoint and still touched.
     2.75rem alone is 33px under a 12px default font. */
  header.reading > button {
    min-inline-size: max(2.75rem, 44px);
    min-block-size: max(2.75rem, 44px);
  }
  /* Android WebView text zoom enlarges glyphs but leaves rem lengths and the
     `em` of a media query alone, so the breakpoints below that hide the
     words never see it: on a phone held sideways or a tablet the words give
     way to an ellipsis after the title, before the bar can scroll. The arrow
     and the star stay whole, and the word stays the button's name. */
  header.reading > button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.3em;
    flex-shrink: 1;
    /* The 44px floor gives the height, not the text: at 200% text zoom the
       padded line was 69px tall in a 54px bar. */
    padding-block: 0;
    line-height: 1.2;
  }
  header.reading .word {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .star.on {
    color: var(--accent);
    border-color: var(--accent);
  }

  .counter {
    color: var(--muted);
    /* Chrome, like everything else on this bar - it was inheriting the body
       size and out-shouting the title beside it. */
    font-size: var(--text-md);
    font-variant-numeric: tabular-nums;
  }
  /* Set by `keepMarking` only when the bar would scroll sideways with
     everything else at its floor. */
  .counter:global(.tight) {
    font-size: var(--text-xs);
  }

  main {
    max-width: var(--page);
    margin-inline: auto;
    padding: 1rem var(--gutter);
  }
  /* Pages are read edge to edge: a reader is not a page of a document. */
  main.reading {
    max-width: none;
    padding-inline: var(--gutter);
  }
  main.bare {
    max-width: none;
    padding: 0;
  }

  .screen.paged {
    display: flex;
    flex-direction: column;
    /* The window, less the sticky header and this padding. */
    min-height: calc(100dvh - var(--chrome) - 2rem);
  }
  .screen.paged.bare {
    min-height: 100dvh;
  }

  /* --- the work --- */

  .work {
    display: flex;
    gap: 1.25rem;
    align-items: flex-start;
    margin-bottom: 1.25rem;
  }

  .lightbox {
    position: fixed;
    inset: 0;
    z-index: 6;
    display: grid;
    place-items: center;
    padding: calc(1rem + var(--safe-top)) 1rem 1rem;
    background: rgb(var(--bg-rgb) / 92%);
    cursor: zoom-out;
    overscroll-behavior: contain;
  }
  .lightbox img {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
    border-radius: var(--radius);
    border: 1px solid var(--image-edge);
  }

  .cover {
    flex: none;
    width: 210px;
    padding: 0;
    background: none;
    border: none;
    cursor: pointer;
    line-height: 0;
  }
  .cover img {
    width: 100%;
    aspect-ratio: 3 / 4;
    object-fit: cover;
    background: var(--surface);
    border: 1px solid var(--image-edge);
    border-radius: var(--radius);
  }
  .cover {
    cursor: zoom-in;
  }
  .cover:hover img {
    border-color: var(--accent);
  }

  .facts {
    min-width: 0;
    /* A title and a tag list do not get to be two thousand pixels wide just
       because the window is. */
    max-width: 68ch;
  }
  .title {
    margin: 0 0 0.35rem;
    line-height: 1.3;
    /* hitomi titles are often one unbroken run of underscores. */
    overflow-wrap: anywhere;
  }
  .other {
    margin: 0 0 0.35rem;
    color: var(--muted);
    font-size: var(--text-md);
  }
  .line {
    margin: 0 0 0.5rem;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .id {
    font-variant-numeric: tabular-nums;
  }
  /* It reads as part of the line it sits in, and the dotted underline is
     what says it does something when pressed. */
  .id :global(.copy) {
    padding: 0.15rem 0;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    text-decoration: underline dotted;
    text-underline-offset: 0.2em;
    cursor: pointer;
    /* Held at the start of the line: a button centres what it says, and
       this one keeps room for the longer "copied". */
    justify-items: start;
  }

  .credits {
    margin: 0 0 0.9rem;
    font-size: var(--text-md);
  }
  .credits a {
    margin-inline-end: 0.5rem;
  }
  .series {
    color: var(--muted);
  }
  .series::before {
    content: '· ';
  }

  .preview {
    margin: 1.5rem 0;
  }
  /* Naming a part of the work's page, not the page. */
  .preview h2 {
    font-size: var(--text-md);
    margin: 0 0 0.6rem;
  }

  .start {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    margin-bottom: 1rem;
  }

  .tags {
    list-style: none;
    padding: 0;
    margin: 0 0 1rem;
    display: flex;
    flex-wrap: wrap;
    gap: 0.3rem;
  }
  .tags li {
    font-size: var(--text-xs);
    padding: 0.12rem 0.45rem;
    border-radius: var(--radius-sm);
    background: var(--surface);
    color: var(--muted);
  }
  .tags li.female {
    background: var(--tag-female-quiet);
    color: var(--tag-female);
  }
  .tags li.male {
    background: var(--tag-male-quiet);
    color: var(--tag-male);
  }

  .keywords {
    margin: 0 0 1rem;
    font-size: var(--text-sm);
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
    align-items: baseline;
  }
  .keywords a {
    text-decoration: none;
    border: 1px solid var(--edge);
    border-radius: 999px;
    padding: 0.1rem 0.55rem;
    /* A chip is a flex item whose minimum width is its longest unbreakable
       run; a long Hangul word under keep-all would widen the row. `anywhere`
       lowers that minimum where WebKit has it (Safari 15.4); `min-width: 0`
       lets the chip shrink on older ones too, where the inherited
       `break-word` then breaks the word inside it. */
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .near {
    margin: 2rem 0 1rem;
  }
  .near h2 {
    font-size: var(--text-md);
    margin: 0 0 0.6rem;
  }
  .shared {
    margin: 0.25rem 0 0;
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .keep {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    align-items: center;
    font-size: var(--text-sm);
  }
  .keep button {
    font-size: var(--text-sm);
    padding: 0.25rem 0.6rem;
  }
  .muted {
    color: var(--muted);
  }

  .status,
  .hint {
    color: var(--muted);
    text-align: center;
  }
  .hint {
    font-size: var(--text-sm);
    margin: 0.6rem 0 0;
  }

  /* A phone spends a third of its screen on the things around the pages
     unless they are told to be smaller. */
  @media (max-width: 640px) {
    /* The room the status bar takes is the whole of this bar's top padding:
       saying `0` here took it away while the height above still counted it
       in, so the buttons rose into the system's own icons. */
    header {
      gap: 0.5rem;
      padding-inline: var(--gutter);
    }
    header.reading {
      gap: 0.375rem;
    }
    header.reading > button {
      padding-inline: 0.6rem;
    }
    header h1 {
      font-size: var(--text-sm);
    }
    main {
      padding: 0.75rem var(--gutter);
    }
    /* The cover is the thing being decided on, and beside a column of text
       it was a hundred and forty pixels of it. It goes above, at the width
       of the screen, the way it is on the shelf this came from. */
    .work {
      flex-direction: column;
      align-items: stretch;
      gap: 0.9rem;
    }
    .cover {
      width: 100%;
      max-width: none;
      align-self: center;
    }
    .cover img {
      /* Tall enough to read the drawing, short enough that what the work is
         still starts on the first screen. */
      max-block-size: 52vh;
      inline-size: auto;
      margin-inline: auto;
      display: block;
    }

    /* One thing to press, across the screen, where a thumb is. Two buttons
       left-aligned under a column left half the row empty. */
    .start {
      display: flex;
      flex-direction: column;
      gap: 0.5rem;
    }
    .start button {
      inline-size: 100%;
      padding-block: 0.7rem;
    }

    .title {
      font-size: var(--text-lg);
    }
    .hint {
      font-size: var(--text-xs);
      margin-top: 0.4rem;
    }
    .keep button {
      font-size: var(--text-md);
      padding: 0.45rem 0.7rem;
    }
  }

  /* A phone, or a bar narrow for its text: an `em` in a media query is the
     reader's default font size, and everything on the bar is sized in rem,
     so at a 24px default the words no longer fit below 960px. 40em is 640px
     at 16px, so nothing changes at the default size. */
  @media (max-width: 640px), (max-width: 40em) {
    /* Back, save, info and the page count were wider than a phone together
       in Japanese and Korean, and in English at 320px. The arrow and the star
       say back and save on their own; their words stay for screen readers. */
    header.reading .word {
      position: absolute;
      width: 1px;
      height: 1px;
      margin: -1px;
      overflow: hidden;
      clip-path: inset(50%);
      white-space: nowrap;
    }
    /* Nobody changes the language of the program from inside a work. */
    header :global(.locale) {
      display: none;
    }
  }

  /* An `em` in a media query is the reader's default font size, so this is
     a bar narrow for its text: 288px at 16px, 360px at 20px, 432px at 24px.
     Three 2.75rem buttons and a page count in the thousands no longer fit
     there even with a title of no width, so the buttons keep 44px and no
     more, the gaps close up and the counter takes the badge size. */
  @media (max-width: 18em) {
    header.reading {
      gap: 0.25rem;
    }
    header.reading > button {
      min-inline-size: 44px;
      min-block-size: 44px;
      padding-inline: 0.4rem;
    }
    header.reading .counter {
      font-size: var(--text-xs);
    }
  }
</style>
