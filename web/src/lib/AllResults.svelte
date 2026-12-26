<script lang="ts">
  import { tick, untrack } from 'svelte'
  import * as api from './api'
  import { listArriving } from './place'
  import { t, number } from './i18n.svelte'
  import { toSearch, type SearchState } from './router'
  import type { Order } from './preferences'
  import Card from './Card.svelte'
  import DialogueHitList from './DialogueHitList.svelte'
  import Grid from './Grid.svelte'
  import TypedText from './TypedText.svelte'
  import NothingFound, { unpickedSaid } from './NothingFound.svelte'

  // 한 검색어를 세 곳에 동시에 던지고, 도착하는 대로 구획을 채운다. 태그
  // 교집합과 대사 유사도는 같은 자로 잴 수 없으므로 한 줄로 섞지 않는다.
  let {
    params,
    order,
    localAvailable,
    dialogueAvailable,
    onfound,
  }: {
    params: SearchState
    /** Settled by the search screen; applies to the tag and dialogue previews only. */
    order: Order
    localAvailable: boolean
    dialogueAvailable: boolean
    /** Called once any section has something in it. */
    onfound?: () => void
  } = $props()

  const PREVIEW = 12
  // Dialogue rows are tall - a card beside a quote - so a long preview would
  // push the other sections off the screen.
  const DIALOGUE_PREVIEW = 5

  type Section<T> = {
    state: 'loading' | 'done' | 'failed'
    total: number
    /** The source gave as many as were asked for, so there are likely more. */
    capped?: boolean
    items: T[]
  }

  let dialogue = $state<Section<api.DialogueHit>>({ state: 'loading', total: 0, items: [] })
  let titles = $state<Section<number>>({ state: 'loading', total: 0, items: [] })
  let tags = $state<Section<number>>({ state: 'loading', total: 0, items: [] })
  /// What the tag index made of the query, for what to offer when nothing
  /// was found.
  let terms = $state<api.Term[]>([])

  const key = $derived([params.query, params.language, params.kind, order].join(' '))
  /// The tag search alone is sorted as well.
  const tagKey = $derived(`${key} ${params.sort}`)

  /// Asks for one section, until the search changes or the screen goes.
  /// Coming back to this list, the card that was opened, and which of its
  /// copies, is only known once every section has answered or failed, and
  /// been drawn, so the restore waits for each.
  function fetching(load: (signal: AbortSignal) => Promise<void>) {
    const controller = new AbortController()
    const arrival = listArriving()
    void load(controller.signal)
      .then(() => tick())
      .finally(arrival.arrived)
    return () => {
      controller.abort()
      arrival.left()
    }
  }

  // One effect per section, each run again only by what it is asked with.
  // Which sections there are is known only when the search screen's
  // statuses answer, and one answering late adds or drops its own section:
  // starting them all again took the others off the page, with the card
  // focus had been put back on, and asked hitomi twice.
  $effect(() => {
    void key
    const available = dialogueAvailable
    dialogue = { state: available ? 'loading' : 'done', total: 0, items: [] }
    if (available) return untrack(() => fetching(loadDialogue))
  })

  $effect(() => {
    void key
    const available = localAvailable
    titles = { state: available ? 'loading' : 'done', total: 0, items: [] }
    if (available) return untrack(() => fetching(loadTitles))
  })

  $effect(() => {
    void tagKey
    tags = { state: 'loading', total: 0, items: [] }
    terms = []
    return untrack(() => fetching(loadTags))
  })

  async function loadDialogue(signal: AbortSignal) {
    try {
      // One more than shown, purely to know whether to say "at least".
      const found = await api.dialogueSearch(params.query, 0, DIALOGUE_PREVIEW + 1, order, signal)
      if (signal.aborted) return
      dialogue = {
        state: 'done',
        total: Math.min(found.hits.length, DIALOGUE_PREVIEW),
        capped: found.hits.length > DIALOGUE_PREVIEW,
        items: found.hits.slice(0, DIALOGUE_PREVIEW),
      }
    } catch {
      if (!signal.aborted) dialogue = { state: 'failed', total: 0, items: [] }
    }
  }

  async function loadTitles(signal: AbortSignal) {
    try {
      const page = await api.metaSearch(
        {
          q: params.query,
          offset: 0,
          limit: PREVIEW,
          language: params.language,
          kind: params.kind,
        },
        signal,
      )
      if (signal.aborted) return
      titles = { state: 'done', total: page.total, items: page.ids }
    } catch {
      if (!signal.aborted) titles = { state: 'failed', total: 0, items: [] }
    }
  }

  async function loadTags(signal: AbortSignal) {
    try {
      const page = await api.search(
        {
          q: params.query,
          offset: 0,
          limit: PREVIEW,
          sort: params.sort,
          language: params.language,
          kind: params.kind,
        },
        order,
        signal,
      )
      if (signal.aborted) return
      tags = { state: 'done', total: page.total, items: page.ids }
      terms = page.terms
    } catch {
      if (!signal.aborted) tags = { state: 'failed', total: 0, items: [] }
    }
  }

  $effect(() => {
    if (dialogue.items.length || titles.items.length || tags.items.length) onfound?.()
  })

  const empty = $derived(
    dialogue.state !== 'loading' &&
      titles.state !== 'loading' &&
      tags.state !== 'loading' &&
      dialogue.items.length === 0 &&
      titles.items.length === 0 &&
      tags.items.length === 0,
  )
  /// Only a tag search that answered can say what it was narrowed by: one
  /// that failed searched nothing.
  const searchedTags = $derived(tags.state === 'done')
  /// What follows "no results for <query>" in the empty line.
  const unpicked = $derived(empty && searchedTags ? unpickedSaid(params) : '')
</script>

{#snippet heading(
  label: string,
  section: { state: string; total: number; capped?: boolean },
  href: string,
)}
  <div class="head">
    <h2>{label}</h2>
    {#if section.state === 'loading'}
      <span class="muted whole-words">{t('common.loading')}</span>
    {:else if section.state === 'failed'}
      <span class="muted whole-words">{t('search.sectionFailed')}</span>
    {:else if section.total > 0}
      <span class="muted whole-words">
        {section.capped
          ? t('search.atLeast', { n: number(section.total) })
          : t('search.results', { n: number(section.total) })}
      </span>
      <a class="more whole-words" {href}>{t('search.narrow')}</a>
    {/if}
  </div>
{/snippet}

{#if dialogueAvailable && (dialogue.state === 'loading' || dialogue.items.length)}
  <section data-list-section="dialogue">
    {@render heading(t('search.scopeDialogue'), dialogue, toSearch({ ...params, scope: 'dialogue' }))}
    {#key params.query}
      <DialogueHitList hits={dialogue.items} />
    {/key}
  </section>
{/if}

{#if localAvailable && (titles.state === 'loading' || titles.items.length)}
  <section data-list-section="local">
    {@render heading(t('search.scopeLocal'), titles, toSearch({ ...params, scope: 'local' }))}
    <Grid>
      {#each titles.items as id (id)}
        <Card {id} level={3} />
      {/each}
    </Grid>
  </section>
{/if}

<section data-list-section="hitomi">
  {@render heading(t('search.scopeHitomi'), tags, toSearch({ ...params, scope: 'hitomi' }))}
  <Grid>
    {#each tags.items as id (id)}
      <Card {id} level={3} />
    {/each}
  </Grid>
</section>

<!-- In the page before its text changes, so the empty result is read out. -->
<p class="muted" class:quiet={!empty} role="status">
  {#if empty}<TypedText key="search.noResultsFor" name="query" text={params.query} />{#if unpicked}{' '}{unpicked}{/if}{/if}
</p>
{#if empty && searchedTags}
  <NothingFound {params} {terms} />
{/if}

<style>
  .quiet {
    margin: 0;
  }
  section {
    margin-bottom: 2rem;
  }
  /* When the row runs short only the heading gives way; the count and the
     link are short and read wrong split, これだけ見る over its arrow. */
  .head h2 {
    font-size: var(--text-base);
    margin: 0;
    min-width: 0;
  }
  .head .muted,
  .head .more {
    flex: none;
    white-space: nowrap;
  }
  .head {
    display: flex;
    align-items: baseline;
    gap: 0.6rem;
    margin-bottom: 0.7rem;
  }
  .muted {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .more {
    margin-inline-start: auto;
    font-size: var(--text-md);
    text-decoration: none;
  }
</style>
