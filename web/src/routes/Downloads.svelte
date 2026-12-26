<script lang="ts">
  import { untrack } from 'svelte'
  import * as api from '../lib/api'
  import { downloaded } from '../lib/library.svelte'
  import { t, type Key } from '../lib/i18n.svelte'
  import AppHeader from '../lib/AppHeader.svelte'
  import Card from '../lib/Card.svelte'
  import CopyNumber from '../lib/CopyNumber.svelte'
  import { copy } from '../lib/clipboard'
  import { galleriesNamed } from '../lib/router'
  import Grid from '../lib/Grid.svelte'
  import TypedText from '../lib/TypedText.svelte'
  import ErrorNote from '../lib/ErrorNote.svelte'
  import { keepScroll } from '../lib/keepScroll.svelte'
  import ViewToggle from '../lib/ViewToggle.svelte'
  import Shelves from '../lib/Shelves.svelte'
  import ShelfPicker from '../lib/ShelfPicker.svelte'
  import { asPicked, onShelf, stillThere, type Picked, moveTo } from '../lib/folders'
  import { heldView, viewNotesHere } from '../lib/place'
  import { numberList } from '../lib/downloads'

  let items = $state<api.DownloadItem[]>([])
  let bytes = $state(0)
  let error = $state<unknown>(null)
  let loading = $state(true)

  type Order = 'added' | 'title' | 'pages' | 'bytes' | 'idDesc' | 'idAsc'
  const ORDERS: { value: Order; key: Key }[] = [
    { value: 'added', key: 'sort.added' },
    { value: 'title', key: 'sort.title' },
    { value: 'pages', key: 'sort.pages' },
    { value: 'bytes', key: 'downloads.biggest' },
    { value: 'idDesc', key: 'sort.idDesc' },
    { value: 'idAsc', key: 'sort.idAsc' },
  ]

  // Back to this entry shows the shelf, order and find a work was opened
  // from, so the card the place is kept by is among the cards it was among.
  const view = heldView()
  const noteView = viewNotesHere()
  let noted: { shelf: Picked; order: Order; find: string } = {
    shelf: asPicked(view.shelf),
    order: ORDERS.find((option) => option.value === view.order)?.value ?? 'added',
    find: typeof view.find === 'string' ? view.find.trim() : '',
  }
  let order = $state(noted.order)
  let shelf = $state(noted.shelf)
  let sought = $state(noted.find)

  let shelves = $state<api.Folder[]>([])
  const shelfNames = $derived(shelves.map((shelf) => shelf.name))

  const move = (id: number, to: string | null) =>
    moveTo(
      items,
      id,
      to,
      (shown) => (items = shown),
      (found) => (shelves = found),
      (cause) => (error = cause),
    )

  /// What copying every number came to, said beside the button.
  let copied = $state('')
  /// One more for every copy, so a repeated answer is said again (see `say`).
  let copies = $state(0)

  /// The numbers of what is on screen - this shelf, this search, in this order.
  async function copyNumbers() {
    const ids = ordered.map((item) => item.id)
    if (!(await copy(numberList(ids)))) copied = t('copy.failed')
    else copied = t('copy.allDone', { n: ids.length })
    copies += 1
  }

  /// Wait after a keystroke before asking, so typing a word asks once.
  const TYPING_PAUSE = 250
  /// How often to ask again while the server is still reading tags.
  const FILLING_POLL = 2000

  /// The server's latest answer, kept on screen while a newer one is asked for
  /// so the list does not empty at every keystroke.
  let answer = $state<{ asked: string; ids: Set<number>; untagged: number; filling: boolean } | null>(
    null,
  )
  let findError = $state<unknown>(null)
  /// Bumped to ask the same thing again.
  let askAgain = $state(0)
  /// Bumped whenever an ask settles, failed or not, so the poll while tags are
  /// being read keeps going past a failed one.
  let settled = $state(0)

  const lookingFor = $derived(sought.trim())
  /// The box says something the server has not answered yet.
  const awaiting = $derived(lookingFor !== '' && answer?.asked !== lookingFor)
  /// Which works are downloaded, as one value: a new or deleted one changes
  /// what a search can find, a page arriving does not.
  const held = $derived(
    items
      .map((item) => item.id)
      .sort((a, b) => a - b)
      .join(','),
  )

  // Tags, and the dictionary that turns a Korean word into one, are on the
  // server, so the matching is too.
  $effect(() => {
    void held
    void askAgain
    const question = lookingFor
    if (!question) {
      answer = null
      findError = null
      return
    }
    const controller = new AbortController()
    const answering = untrack(() => answer?.asked === question)
    // A failure belongs to the question it answered, not to the next one.
    if (!answering) findError = null
    const timer = setTimeout(() => void find(question, controller.signal), answering ? 0 : TYPING_PAUSE)
    return () => {
      clearTimeout(timer)
      controller.abort()
    }
  })

  // A find is noted once it is answered: Safari refuses history writes that
  // come too fast, and the place's own notes share them. Keys closer together
  // than the typing pause ask, and so write, once; a reader who pauses longer
  // between keys writes once a key, a few a second at most, which is far
  // under that limit.
  $effect(() => {
    const find = lookingFor === '' || answer?.asked === lookingFor ? lookingFor : noted.find
    if (shelf === noted.shelf && order === noted.order && find === noted.find) return
    noted = { shelf, order, find }
    noteView(noted)
  })

  $effect(() => {
    void settled
    if (!lookingFor || !answer?.filling) return
    const timer = setTimeout(() => (askAgain += 1), FILLING_POLL)
    return () => clearTimeout(timer)
  })

  async function find(question: string, signal: AbortSignal) {
    try {
      const found = await api.findDownloads(question, signal)
      // The box changed or emptied while this was on its way.
      if (signal.aborted) return
      answer = { asked: question, ids: new Set(found.ids), untagged: found.untagged, filling: found.filling }
      findError = null
      settled += 1
    } catch (cause) {
      if (signal.aborted || (cause instanceof DOMException && cause.name === 'AbortError')) return
      findError = cause
      settled += 1
    }
  }

  /// What the search has to say about itself: still asking for a first answer,
  /// or how complete the answer it has is.
  const searchNote = $derived.by(() => {
    if (!lookingFor) return ''
    if (!answer) return t('common.loading')
    const said: string[] = []
    if (answer.filling) said.push(t('downloads.filling'))
    if (answer.untagged > 0) said.push(t('downloads.untagged', { n: answer.untagged }))
    return said.join(' ')
  })

  const ordered = $derived.by(() => {
    if (lookingFor && !answer) return []
    const sorted = onShelf(items, shelf).filter((item) => !lookingFor || answer?.ids.has(item.id))
    if (order === 'title') sorted.sort((a, b) => (a.title ?? '').localeCompare(b.title ?? ''))
    else if (order === 'pages') sorted.sort((a, b) => b.pages - a.pages)
    else if (order === 'bytes') sorted.sort((a, b) => b.bytes - a.bytes)
    else if (order === 'idDesc') sorted.sort((a, b) => b.id - a.id)
    else if (order === 'idAsc') sorted.sort((a, b) => a.id - b.id)
    else sorted.sort((a, b) => b.added_at - a.added_at)
    return sorted
  })

  // Coming back out of a work should land where the list was left.
  $effect(() => keepScroll('downloads', () => ordered.length > 0))

  $effect(() => {
    void load()
    // A running job changes what is on disk; keep the bars honest.
    const timer = setInterval(() => {
      if (items.some((i) => i.job.running)) void load()
    }, 2000)
    return () => clearInterval(timer)
  })

  async function load() {
    try {
      const list = await api.downloads()
      items = list.items
      downloaded.replace(list.items)
      bytes = list.bytes
      try {
        shelves = await api.folders()
        shelf = stillThere(shelf, shelves, list.items)
      } catch {
        // Without the shelves the one picked cannot be told from one gone
        // since, so it is left as it is.
        shelves = []
      }
      error = null
    } catch (cause) {
      error = cause
    } finally {
      loading = false
    }
  }

  /// The one work whose delete was pressed, waiting to be confirmed. Its
  /// pages were fetched one at a time and a mispress took all of them.
  let doubting = $state<number | null>(null)

  /// Picking several to delete at once.
  let selecting = $state(false)
  let picked = $state(new Set<number>())
  /// The picked works were asked to go, and are waiting to be confirmed.
  let doubtingPicked = $state(false)
  /// What the last delete came to.
  let deleted = $state('')
  /// One more for every delete, so a repeated answer is said again (see `say`).
  let deletes = $state(0)

  const pickedBytes = $derived(
    items.filter((item) => picked.has(item.id)).reduce((sum, item) => sum + item.bytes, 0),
  )
  const allPicked = $derived(ordered.length > 0 && ordered.every((item) => picked.has(item.id)))

  function pick(id: number) {
    const next = new Set(picked)
    if (next.has(id)) next.delete(id)
    else next.add(id)
    picked = next
    doubtingPicked = false
  }

  /// Everything this shelf is showing, or nothing if it all already is.
  function pickAll() {
    picked = allPicked ? new Set() : new Set(ordered.map((item) => item.id))
    doubtingPicked = false
  }

  function stopSelecting() {
    selecting = false
    picked = new Set()
    doubtingPicked = false
  }

  /// Deletes each in turn and says how many went. One that will not go is
  /// reported and the rest still are.
  async function remove(ids: number[]) {
    let gone = 0
    try {
      for (const id of ids) {
        await api.removeDownload(id)
        gone += 1
      }
    } catch (cause) {
      error = cause
    }
    deleted = t('downloads.deleted', { n: gone })
    deletes += 1
    doubting = null
    stopSelecting()
    await load()
  }

  async function resume(id: number) {
    try {
      await api.startDownload(id)
      await load()
    } catch (cause) {
      error = cause
    }
  }

  let asked = $state('')
  let asking = $state(false)
  /// What the last list of numbers came to, said under the box.
  let started = $state('')
  /// What in that list was not a work number, said after the rest as typed.
  let notNumbers = $state('')
  /// One more for every answer, so each is a new node in the live region.
  let answers = $state(0)

  /// Starts every work a pasted list names, one after another, and says how
  /// that went: started, already here, or refused and why.
  async function downloadNumbers(event: SubmitEvent) {
    event.preventDefault()
    const { ids, unknown } = galleriesNamed(asked)
    if (ids.length === 0) return say(t('downloads.queuedNone'), unknown.join(', '))
    // The last answer stays, dimmed and marked busy, until the new one
    // replaces both halves at once: an emptied line took its room away while
    // the works were being started, and everything under it moved.
    asking = true
    const had = new Set(items.filter((item) => item.complete).map((item) => item.id))
    // Asked before the server is, which would refuse them in English.
    const busy = new Set(items.filter((item) => item.job.running).map((item) => item.id))
    const said: string[] = []
    const failed: string[] = []
    let begun = 0
    for (const id of ids) {
      if (had.has(id) || busy.has(id)) continue
      try {
        await api.startDownload(id)
        begun += 1
      } catch (cause) {
        failed.push(`#${id} (${cause instanceof Error ? cause.message : String(cause)})`)
      }
    }
    if (begun) said.push(t('downloads.queued', { n: begun }))
    const already = ids.filter((id) => had.has(id)).length
    if (already) said.push(t('downloads.queuedHad', { n: already }))
    const running = ids.filter((id) => busy.has(id)).length
    if (running) said.push(t('downloads.queuedBusy', { n: running }))
    if (failed.length) said.push(t('downloads.queuedFailed', { list: failed.join(', ') }))
    if (begun) asked = ''
    say(said.join(' · '), unknown.join(', '))
    await load()
  }

  /// Screen readers hear the accessibility tree's changes, not the DOM's: a
  /// text node emptied and refilled in one task, or set to the words it had,
  /// is no change there. Each answer is a new node instead, so an answer
  /// worded like the last one is said again, and the line never empties.
  function say(answer: string, unknown: string) {
    started = answer
    notNumbers = unknown
    answers += 1
    asking = false
  }

  const size = (n: number) =>
    n >= 1073741824
      ? `${(n / 1073741824).toFixed(1)} GB`
      : n >= 1048576
        ? `${(n / 1048576).toFixed(1)} MB`
        : `${Math.max(1, Math.round(n / 1024))} KB`
</script>

<AppHeader active="downloads" />

<main>
  <h1>{t('nav.downloads')}</h1>
  <!-- Above everything else, and there with nothing downloaded yet: it is
       how a first download can start from here. -->
  <form class="by-number" onsubmit={downloadNumbers}>
    <input
      bind:value={asked}
      placeholder="777000777, 777000778"
      aria-label={t('downloads.byNumber')}
      inputmode="text"
      autocomplete="off"
    />
    <button type="submit" disabled={asking || !asked.trim()}>{t('downloads.byNumberButton')}</button>
  </form>
  <p
    class="muted started"
    class:quiet={!started && !notNumbers}
    class:stale={asking}
    role="status"
    aria-busy={asking || undefined}
  >
    {#key answers}<span>{started}{#if notNumbers}{started ? ' · ' : ''}<TypedText key="downloads.queuedUnknown" name="list" text={notNumbers} />{/if}</span>{/key}
  </p>
  <!-- Out here rather than with the list: deleting the last of them takes
       the list away, and the screen still has to say what happened. -->
  <p class="muted deleted" class:quiet={!deleted} role="status">{#key deletes}<span>{deleted}</span>{/key}</p>
  {#if error}
    <ErrorNote {error} onretry={load} />
  {:else if loading}
    <p class="muted">{t('common.loading')}</p>
  {:else if items.length === 0}
    <p class="muted">{t('downloads.empty')}</p>
  {:else}
    <Shelves works={items} {shelves} bind:picked={shelf} onchange={(next) => (shelves = next)} />
    <input
      class="find"
      type="search"
      bind:value={sought}
      placeholder={t('downloads.find')}
      aria-label={t('downloads.find')}
      autocomplete="off"
    />
    <div class="tidy">
      <p class="muted whole-words">
        {t('downloads.works', { n: items.length })}
        &middot; {t('downloads.onDisk', { size: size(bytes) })}
        {#if lookingFor && answer}&middot; {t('downloads.found', { n: ordered.length })}{/if}
      </p>
      <!-- What to do with the list, and how to look at it, on lines of their
           own: four controls and a dropdown on one line left a phone
           breaking "copy all numbers" over three. -->
      <div class="how">
        {#if !selecting}
          <button onclick={() => (selecting = true)}>{t('downloads.select')}</button>
        {/if}
        <button onclick={copyNumbers}>{t('copy.all')}</button>
      </div>
      <div class="how">
        <ViewToggle />
        {#if items.length > 1}
          <label class="order">
            <span class="whole-words">{t('sort.by')}</span>
            <select bind:value={order}>
              {#each ORDERS as option (option.value)}
                <option value={option.value}>{t(option.key)}</option>
              {/each}
            </select>
          </label>
        {/if}
      </div>
    </div>
    <p class="muted copied" class:quiet={!copied} role="status">{#key copies}<span>{copied}</span>{/key}</p>

    <!-- Held at the top while picking, so what to do with the picked ones
         is in reach however far down the list they were picked. -->
    {#if selecting}
    <div class="picking">
      {#if doubtingPicked}
        <p>{t('downloads.deleteMany', { n: picked.size, size: size(pickedBytes) })}</p>
        <button class="danger" onclick={() => void remove([...picked])}>
          {t('downloads.deletePicked', { n: picked.size })}
        </button>
        <button onclick={() => (doubtingPicked = false)}>{t('common.cancel')}</button>
      {:else}
        <button onclick={pickAll}>{allPicked ? t('downloads.selectNone') : t('downloads.selectAll')}</button>
        <button class="danger" disabled={picked.size === 0} onclick={() => (doubtingPicked = true)}>
          {t('downloads.deletePicked', { n: picked.size })}
        </button>
        <button onclick={stopSelecting}>{t('common.cancel')}</button>
      {/if}
    </div>
    {/if}

    <!-- Always in the page, so each change is announced. -->
    <p class="muted note" class:quiet={!searchNote} role="status">{searchNote}</p>

    {#if lookingFor && findError}
      <ErrorNote error={findError} onretry={() => (askAgain += 1)} />
    {:else if lookingFor && answer && !awaiting && ordered.length === 0}
      <p class="muted" role="status">{t('downloads.noMatch')}</p>
    {/if}

    <div aria-busy={awaiting}>
    <Grid>
      {#each ordered as item (item.id)}
        <div class="entry" class:picked={picked.has(item.id)}>
          <div class="work">
            <Card
              id={item.id}
              preset={{
                id: item.id,
                title: item.title,
                language: item.language,
                kind: null,
                pages: item.pages,
                thumbnail_hash: null,
              }}
            />
            {#if selecting}
              <!-- Over the whole card while picking: pressing a work picks it
                   rather than opening it. -->
              <label class="pick">
                <input
                  type="checkbox"
                  checked={picked.has(item.id)}
                  onchange={() => pick(item.id)}
                  aria-label={t('downloads.pick', { title: item.title ?? `#${item.id}` })}
                />
              </label>
            {/if}
          </div>
          <!-- How much is on disk is on the cover already; a bar under it is
               only worth its room while pages are arriving or failing. -->
          {#if item.job.running || item.job.failed}
            <div class="bar" style:--done={`${item.pages ? (item.have / item.pages) * 100 : 0}%`}>
              <span>
                {item.have} / {item.pages}
                {#if item.job.running}&middot; {t('gallery.downloading')}{/if}
                {#if item.job.failed}&middot; {t('downloads.failed', { n: item.job.failed })}{/if}
              </span>
            </div>
          {/if}
          {#if !selecting}
            <div class="actions">
              {#if !item.complete && !item.job.running}
                <button onclick={() => resume(item.id)}>{t('gallery.getRest')}</button>
              {/if}
              <!-- Everything else a work's download can be told, folded
                   away: under every cover it was a dropdown and three
                   buttons over two lines, and the list was mostly buttons. -->
              <details class="more" ontoggle={() => doubting === item.id && (doubting = null)}>
                <summary
                  aria-label={t('downloads.manage', { title: item.title ?? `#${item.id}` })}
                  title={t('downloads.manage', { title: item.title ?? `#${item.id}` })}
                >&middot;&middot;&middot;</summary>
                <div class="menu">
                  <ShelfPicker
                    id={item.id}
                    folder={item.folder}
                    title={item.title ?? `#${item.id}`}
                    shelves={shelfNames}
                    onmove={(id, to) => void move(id, to)}
                  />
                  {#if doubting === item.id}
                    <p>{t('downloads.deleteOne')}</p>
                    <div class="row">
                      <button class="danger" onclick={() => void remove([item.id])}>{t('downloads.delete')}</button>
                      <button onclick={() => (doubting = null)}>{t('common.cancel')}</button>
                    </div>
                  {:else}
                    <div class="row">
                      <CopyNumber id={item.id} label={t('copy.one')} />
                      <button class="danger" onclick={() => (doubting = item.id)}>{t('downloads.delete')}</button>
                    </div>
                  {/if}
                </div>
              </details>
            </div>
          {/if}
        </div>
      {/each}
    </Grid>
    </div>
  {/if}
</main>

<style>
  .tidy {
    margin-top: 0.6rem;
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: space-between;
    gap: 0.4rem 1rem;
  }
  .how {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem;
  }
  .how > :global(button) {
    white-space: nowrap;
  }
  .order {
    display: flex;
    align-items: center;
    gap: 0.4rem;
    color: var(--muted);
    font-size: var(--text-md);
  }

  h1 {
    margin: 0.25rem 0 1rem;
  }
  main {
    max-width: var(--page);
    margin-inline: auto;
    padding: 1rem var(--gutter);
  }
  .muted {
    color: var(--muted);
    margin: 0 0 1rem;
  }
  .entry {
    display: grid;
    gap: 0.35rem;
    /* A grid item is otherwise as wide as its longest line, and a tag line
       kept to one line made a whole card wider than its column - its cover
       taller with it, by keeping its shape, and its neighbour stretched to
       match. Both the box and the one column inside it have to be allowed
       to be narrower than that line. */
    min-width: 0;
    grid-template-columns: minmax(0, 1fr);
    /* A row is as tall as its tallest work; the others keep their own
       height at the top of it rather than stretching what is under their
       covers to match. */
    align-content: start;
  }
  .bar {
    position: relative;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    font-size: var(--text-xs);
    /* The count climbs while the job runs; digits that change width make
       the bar twitch. */
    font-variant-numeric: tabular-nums;
    padding: 0.15rem 0.4rem;
    overflow: hidden;
  }
  .bar::before {
    content: '';
    position: absolute;
    inset: 0 auto 0 0;
    width: var(--done);
    background: rgb(var(--accent-rgb) / 35%);
  }
  .bar span {
    position: relative;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: start;
    gap: 0.35rem;
  }
  .more {
    margin-inline-start: auto;
    display: grid;
    justify-items: end;
    gap: 0.35rem;
    flex-basis: auto;
  }
  .more[open] {
    flex-basis: 100%;
  }
  /* Drawn as one of the buttons beside it rather than as a disclosure
     triangle: it is the way to the rest of what can be done. */
  .more summary {
    list-style: none;
    cursor: pointer;
    /* The same small button open or shut, at the end of its line: a
       details element does not take the grid it is given everywhere, and
       open it pulled this across the whole card. */
    display: block;
    inline-size: max-content;
    margin-inline-start: auto;
    min-inline-size: 2.25rem;
    padding: 0.15rem 0.45rem;
    border: 1px solid var(--edge);
    border-radius: var(--radius-sm);
    background: var(--surface);
    text-align: center;
    font-size: var(--text-sm);
    letter-spacing: 0.1em;
  }
  .more summary::-webkit-details-marker {
    display: none;
  }
  .more[open] summary {
    border-color: var(--accent);
  }
  .menu {
    justify-self: stretch;
    display: grid;
    gap: 0.35rem;
  }
  .menu .row {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
  }
  /* Always in the page so the next copy is announced; taking no room while
     it has nothing to say. */
  .note.quiet,
  .copied.quiet,
  .started.quiet,
  .deleted.quiet {
    margin: 0;
  }

  .picking {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
    margin-bottom: 0.75rem;
  }
  .picking {
    position: sticky;
    /* Below the phone's status bar, which the page is drawn under. */
    top: var(--safe-top);
    z-index: 2;
    padding: 0.5rem 0;
    background: var(--bg);
  }
  .picking p,
  .menu p {
    margin: 0;
    flex-basis: 100%;
    font-size: var(--text-sm);
  }
  /* Taking something off the device, said in the colour that is only used
     for that. */
  .danger {
    color: var(--danger);
    border-color: var(--danger);
  }

  .work {
    position: relative;
  }
  .pick {
    position: absolute;
    inset: 0;
    z-index: 1;
    display: flex;
    align-items: flex-start;
    justify-content: flex-start;
    padding: 0.5rem;
    cursor: pointer;
  }
  .pick input {
    inline-size: 1.5rem;
    block-size: 1.5rem;
    accent-color: var(--accent);
  }
  .entry.picked .work {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
    border-radius: var(--radius);
  }
  .find {
    width: 100%;
    margin-bottom: 0.75rem;
  }
  .by-number {
    display: flex;
    gap: 0.5rem;
    margin-bottom: 0.5rem;
  }
  .by-number input {
    flex: 1;
    min-width: 0;
  }
  .started {
    overflow-wrap: anywhere;
  }
  /* The last answer while the next is asked for: still there for the
     line's height, but no longer read as what is true now. */
  .started.stale {
    opacity: 0.5;
  }
  /* `:global` for the one that is a component of its own: scoped styles
     stop at its edge, and it came out a size larger than its neighbours. */
  .actions :global(button) {
    font-size: var(--text-sm);
    padding: 0.15rem 0.45rem;
  }
</style>
