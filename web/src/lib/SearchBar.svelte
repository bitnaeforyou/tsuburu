<script lang="ts">
  import { untrack } from 'svelte'
  import type { Mode, Scope, Sort, SearchState } from './router'
  import * as api from './api'
  import { meaningSearchOffered } from './meaning'
  import { kindName, namespaced, number, t, type Key } from './i18n.svelte'
  import ViewToggle from './ViewToggle.svelte'
  import { forget, recent, remember as rememberSearch } from './recent'

  // 검색 실행과 필터는 같은 성격의 도구이므로 한 줄에 모은다. 제출은 텍스트가
  // 아니라 아이콘이다. 위 줄의 Search 탭과 글자가 같으면 무엇이 이동이고
  // 무엇이 실행인지 구분할 수 없다.
  let {
    params,
    onchange,
    onreload,
    reloading = false,
    localAvailable = false,
    dialogueSupported = false,
  }: {
    params: SearchState
    onchange: (changes: Partial<SearchState>) => void
    /// Ask hitomi the same question again, rather than answering from what
    /// is already held. Sits with the filters because it is the same kind of
    /// thing: not where you are, but what you are looking at.
    onreload?: () => void
    reloading?: boolean
    /** Whether a metadata snapshot is loaded; enables the local scope. */
    localAvailable?: boolean
    /**
     * Whether dialogue can be searched here. Offered before anything is in
     * the index, so a new reader can find that it exists; the search screen
     * explains an empty one.
     */
    dialogueSupported?: boolean
  } = $props()

  const SORTS: { value: Sort; key: Key }[] = [
    { value: 'date', key: 'search.sortDate' },
    { value: 'today', key: 'search.sortToday' },
    { value: 'week', key: 'search.sortWeek' },
    { value: 'month', key: 'search.sortMonth' },
    { value: 'year', key: 'search.sortYear' },
  ]
  const LANGUAGES = ['all', 'korean', 'japanese', 'english', 'chinese', 'spanish']
  const KINDS = ['all', 'doujinshi', 'manga', 'artistcg', 'gamecg', 'imageset']

  let input = $state(untrack(() => params.query))
  /// The query the box was last told about. Every navigation hands over a
  /// fresh `params`, so syncing on that alone threw away whatever had been
  /// typed and not yet submitted - change a filter chip and the words were
  /// gone.
  let told = untrack(() => params.query)

  $effect(() => {
    if (params.query === told) return
    told = params.query
    input = params.query
  })

  // Five of these side by side want 884px and a phone has 390, so they wrapped
  // to three rows above every screen. On a phone they fold away behind one
  // line that says what is currently narrowed; on anything wider they are
  // simply there, and the line is not drawn.
  let wide = $state(true)
  let opened = $state(false)

  $effect(() => {
    const roomy = matchMedia('(min-width: 641px)')
    const read = () => (wide = roomy.matches)
    read()
    roomy.addEventListener('change', read)
    return () => roomy.removeEventListener('change', read)
  })

  /// What the filters are set to, for the line that stands in for them.
  const narrowed = $derived(
    [
      params.scope !== 'all' ? t(`search.scope${params.scope[0].toUpperCase()}${params.scope.slice(1)}` as Key) : null,
      params.sort !== 'date' ? t(SORTS.find((s) => s.value === params.sort)?.key ?? 'search.sortDate') : null,
      params.language !== 'all' ? t(`lang.${params.language}` as Key) : null,
      params.kind !== 'all' ? kindName(params.kind) : null,
    ].filter(Boolean),
  )

  // --- what else the reader might have meant ---
  //
  // hitomi's vocabulary is not guessable: `sole female`, `mosaic censorship`,
  // `nakadashi`. Typing a few letters and being shown the words that exist is
  // the difference between searching and guessing. The same list carries what
  // was looked for lately, for when the box is empty.

  let words = $state<api.Word[]>([])
  let asking: AbortController | null = null
  let open = $state(false)
  /// Which row the arrow keys are on, -1 for none.
  let at = $state(-1)

  /// Read when the list opens rather than watched: it only changes because
  /// of something done here.
  let looked = $state<string[]>([])
  const rows = $derived(
    input.trim()
      ? words.map((w) => ({
          used: w.used,
          // Who a word is about, said in the reader's language; what is
          // searched keeps hitomi's prefix.
          shown: namespaced(w.shown),
          works: w.works,
          was: false,
        }))
      : looked.map((q) => ({ used: q, shown: q, works: undefined, was: true })),
  )

  $effect(() => {
    const typed = input.trim()
    at = -1
    if (!typed) {
      words = []
      return
    }
    // A word is typed a letter at a time; the ones on the way are not
    // questions worth asking.
    const timer = setTimeout(() => {
      asking?.abort()
      asking = new AbortController()
      void api
        .words(typed, asking.signal)
        .then((found) => (words = found))
        .catch(() => {})
    }, 120)
    return () => clearTimeout(timer)
  })

  function take(used: string) {
    input = used
    open = false
    onchange({ query: used })
  }

  function onKey(event: KeyboardEvent) {
    if (!open || rows.length === 0) return
    if (event.key === 'ArrowDown') {
      event.preventDefault()
      at = (at + 1) % rows.length
    } else if (event.key === 'ArrowUp') {
      event.preventDefault()
      at = at <= 0 ? rows.length - 1 : at - 1
    } else if (event.key === 'Enter' && at >= 0) {
      event.preventDefault()
      take(rows[at].used)
    } else if (event.key === 'Escape') {
      open = false
    }
  }

  function submit(event: SubmitEvent) {
    event.preventDefault()
    open = false
    const asked = input.trim()
    rememberSearch(asked)
    looked = recent()
    onchange({ query: asked })
  }

  function clear() {
    input = ''
    onchange({ query: '' })
  }
</script>

<search class="toolbar">
  <form onsubmit={submit}>
    <input
      bind:value={input}
      placeholder={params.scope === 'local'
        ? t('search.placeholderLocal')
        : t('search.placeholder')}
      aria-label={t('nav.search')}
      autocomplete="off"
      role="combobox"
      aria-expanded={open && rows.length > 0}
      aria-controls="search-words"
      aria-autocomplete="list"
      onfocus={() => {
        looked = recent()
        open = true
      }}
      onkeydown={onKey}
      onblur={() => setTimeout(() => (open = false), 150)}
    />
    {#if input}
      <button type="button" class="clear" onclick={clear} aria-label={t('search.clear')}>&times;</button>
    {/if}
    <button type="submit" class="submit" aria-label={t('nav.search')} title={t('nav.search')}>
      <svg viewBox="0 0 20 20" aria-hidden="true" width="16" height="16">
        <circle cx="9" cy="9" r="5.5" fill="none" stroke="currentColor" stroke-width="1.5" />
        <line x1="13" y1="13" x2="17.5" y2="17.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
      </svg>
    </button>

    {#if open && rows.length > 0}
      <ul class="words" id="search-words" role="listbox">
        <li class="what">
          {input.trim() ? t('search.words') : t('search.recent')}
          {#if !input.trim()}
            <button
              type="button"
              class="wipe"
              onclick={() => {
                forget()
                looked = []
              }}
            >{t('search.forgetAll')}</button>
          {/if}
        </li>
        {#each rows as row, i (row.used)}
          <li>
            <button
              type="button"
              class="word"
              class:on={i === at}
              role="option"
              aria-selected={i === at}
              onclick={() => take(row.used)}
            >
              <span class="said">{row.shown}</span>
              <!-- What hitomi calls it, when that is not what is shown: the
                   form that can be typed into this box. -->
              {#if row.shown !== row.used}<span class="orig">{row.used}</span>{/if}
              <!-- How many works it has: the reason this one is above that
                   one, and the difference between two readings of a word. -->
              {#if row.works !== undefined}
                <span class="many">{number(row.works)}</span>
              {/if}
            </button>
            {#if row.was}
              <button
                type="button"
                class="drop"
                aria-label={t('search.forgetOne', { query: row.used })}
                onclick={() => {
                  forget(row.used)
                  looked = recent()
                }}
              >&times;</button>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </form>

  <ViewToggle />

  {#if onreload}
    <button
      class="again"
      onclick={onreload}
      disabled={reloading}
      title={t('search.reload')}
      aria-label={t('search.reload')}
    >
      <span aria-hidden="true">↻</span>
    </button>
  {/if}

  <details class="fold" open={wide || opened} ontoggle={(e) => (opened = e.currentTarget.open)}>
    <summary>
      {narrowed.length ? narrowed.join(' · ') : t('search.filters')}
    </summary>
    <div class="filters">
      {#if localAvailable || dialogueSupported}
        <label>
          <span class="whole-words">{t('search.in')}</span>
          <select value={params.scope} onchange={(e) => onchange({ scope: e.currentTarget.value as Scope })}>
            <option value="all">{t('search.scopeAll')}</option>
            <option value="hitomi">{t('search.scopeHitomi')}</option>
            {#if localAvailable}<option value="local">{t('search.scopeLocal')}</option>{/if}
            {#if dialogueSupported}<option value="dialogue">{t('search.scopeDialogue')}</option>{/if}
          </select>
        </label>
      {/if}

      <!-- Only the dialogue can be asked either way, so only there is it asked. -->
      {#if meaningSearchOffered && params.scope === 'dialogue'}
        <label>
          <span class="whole-words">{t('dialogue.mode')}</span>
          <select
            value={params.mode}
            onchange={(e) => onchange({ mode: e.currentTarget.value as Mode })}
          >
            <option value="words">{t('dialogue.modeWords')}</option>
            <option value="meaning">{t('dialogue.modeMeaning')}</option>
          </select>
        </label>
      {/if}
      <!-- The snapshot has no popularity data, so sorting is offered wherever
           hitomi is being asked - which includes asking every source at once,
           where it was already being honoured but could not be reached. -->
      {#if params.scope === 'hitomi' || params.scope === 'all'}
        <label>
          <span class="whole-words">{t('search.sort')}</span>
          <select value={params.sort} onchange={(e) => onchange({ sort: e.currentTarget.value as Sort })}>
            {#each SORTS as option (option.value)}
              <option value={option.value}>{t(option.key)}</option>
            {/each}
          </select>
        </label>
      {/if}
      <label>
        <span class="whole-words">{t('search.language')}</span>
        <select value={params.language} onchange={(e) => onchange({ language: e.currentTarget.value })}>
          {#each LANGUAGES as value (value)}
            <option {value}>{t(`lang.${value}` as Key)}</option>
          {/each}
        </select>
      </label>
      <label>
        <span class="whole-words">{t('search.type')}</span>
        <select value={params.kind} onchange={(e) => onchange({ kind: e.currentTarget.value })}>
          {#each KINDS as value (value)}
            <option {value}>{kindName(value)}</option>
          {/each}
        </select>
      </label>
    </div>
  </details>
</search>

<style>
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.75rem 1.25rem;
    padding: 0.7rem var(--gutter);
    background: var(--bg);
    border-block-end: 1px solid var(--line);
  }

  .again {
    display: grid;
    place-items: center;
    inline-size: 2.5rem;
    block-size: 2.5rem;
    padding: 0;
    font-size: 1.1rem;
    line-height: 1;
    color: var(--muted);
    background: none;
    border: none;
    border-radius: var(--radius);
  }

  .again:hover:not(:disabled) {
    color: var(--text);
    background: var(--raised);
  }

  /* Turning while it works is the only sign anything is happening: the list
     below does not change until the answer comes back. */
  .again:disabled span {
    animation: turn 0.9s linear infinite;
  }

  @keyframes turn {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .again:disabled span {
      animation: none;
      opacity: 0.5;
    }
  }

  form {
    position: relative;
    display: flex;
    align-items: center;
    flex: 1 1 22rem;
    max-width: 40rem;
  }

  input {
    width: 100%;
    padding-inline-end: 4.2rem;
  }

  /* Square, like every other icon-only tool here. Both of these ride inside
     the box rather than beside it, which is the one place a target can end
     up smaller than the thing it sits on. */
  .submit {
    position: absolute;
    inset-inline-end: 0.25rem;
    display: grid;
    place-items: center;
    inline-size: 2rem;
    block-size: 2rem;
    padding: 0;
    background: transparent;
    border-color: transparent;
    color: var(--muted);
  }
  .submit:hover {
    color: var(--accent);
    border-color: transparent;
  }

  .clear {
    position: absolute;
    /* Clear of the magnifier, which is now a 2rem square ending 0.25rem in. */
    inset-inline-end: 2.35rem;
    display: grid;
    place-items: center;
    inline-size: 2rem;
    block-size: 2rem;
    padding: 0;
    background: transparent;
    border-color: transparent;
    color: var(--muted);
    font-size: var(--text-lg);
    line-height: 1;
  }
  .clear:hover {
    color: var(--text);
    border-color: transparent;
  }

  .fold {
    flex: 1 1 auto;
  }
  .fold > summary {
    display: none;
  }

  /* Over the results rather than pushing them down: the box is at the top of
     a list that is already there, and moving it while someone types is worse
     than covering it. */
  .words {
    position: absolute;
    inset-inline: 0;
    top: calc(100% + 0.3rem);
    z-index: 4;
    list-style: none;
    margin: 0;
    padding: 0.3rem;
    max-height: 60vh;
    overflow-y: auto;
    overscroll-behavior: contain;
    background: var(--bg);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: 0 6px 16px -8px #00000040, 0 2px 6px -4px #00000030;
  }
  .words li {
    display: flex;
    align-items: center;
    gap: 0.2rem;
  }
  .what {
    justify-content: space-between;
    color: var(--muted);
    font-size: var(--text-xs);
    padding: 0.2rem 0.5rem 0.35rem;
  }
  .wipe {
    padding: 0.35rem 0.5rem;
    font-size: var(--text-xs);
    background: transparent;
    border: 1px solid transparent;
    color: var(--muted);
  }
  .wipe:hover:not(:disabled) {
    color: var(--text);
    background: var(--raised);
    border-color: transparent;
  }
  .word {
    flex: 1;
    display: flex;
    align-items: baseline;
    gap: 0.5rem;
    text-align: start;
    padding: 0.45rem 0.5rem;
    background: transparent;
    border-color: transparent;
    border-radius: var(--radius-sm);
    font-size: var(--text-base);
  }
  .word:hover,
  .word.on {
    background: var(--surface);
    border-color: transparent;
  }
  .orig {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  /* At the far end, so the eye can run down the column: this is the order
     the list is in, and the reason one reading of a word is above another. */
  .many {
    margin-inline-start: auto;
    color: var(--muted);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }
  /* Quiet until reached for, like every other icon-only tool here, and big
     enough to hit: 0.2rem around a glyph was a target a third of the floor,
     sitting inside a row that is itself pressable. */
  .drop {
    display: grid;
    place-items: center;
    inline-size: 2rem;
    block-size: 2rem;
    padding: 0;
    background: transparent;
    border: 1px solid transparent;
    color: var(--muted);
    line-height: 1;
  }
  .drop:hover:not(:disabled) {
    color: var(--text);
    background: var(--raised);
    border-color: transparent;
  }

  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: 0.9rem;
    font-size: var(--text-md);
    color: var(--muted);
  }

  /* A filter under 16px makes iOS zoom the whole page the moment it opens,
     and the way back out is a pinch. */
  @media (max-width: 640px) {
    .filters select {
      font-size: var(--text-base);
    }

    /* The tools and the filters share one line. Given a whole row of its
       own, the word `Filters` sat alone under a row that was itself mostly
       empty - three rows of chrome before a single result. */
    .fold {
      flex: 1 1 auto;
      min-inline-size: 0;
    }
    /* The line that stands in for them names what is narrowed, so nothing is
       hidden without saying so. */
    .fold > summary {
      display: list-item;
      cursor: pointer;
      color: var(--muted);
      font-size: var(--text-md);
      /* Tall enough to press, and it sits beside two icon buttons that are
         forty pixels: a line of text between them would not look like one of
         them. */
      padding: 0.6rem 0;
      list-style-position: inside;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .fold[open] > summary {
      margin-bottom: 0.6rem;
    }
    .filters {
      gap: 0.75rem 0.9rem;
    }

    /* The box keeps a row to itself; everything else shares the next one. */
    .toolbar {
      gap: 0 0.7rem;
      padding-block: 0.5rem;
    }
    .toolbar form {
      flex: 1 1 100%;
    }
  }

  .filters label {
    display: flex;
    align-items: center;
    gap: 0.35rem;
  }

  /* Shape comes from the one rule every dropdown here shares; this says only
     that a filter reads as darker than the words beside it. */
  .filters select {
    color: var(--text);
  }

  /* A phone fits two of the three filters on a line. They used to keep one
     line and slide sideways, but the scrollbar was hidden and nothing else
     said so, which left the third one off the edge of a 320px screen with no
     way to know it was there. One more row is the cheaper price. */
  @media (max-width: 640px) {
    .toolbar {
      padding: 0.6rem var(--gutter);
      gap: 0.6rem;
    }

    form {
      flex: 1 1 100%;
      max-width: none;
    }

    .filters {
      width: 100%;
      gap: 0.5rem 0.75rem;
    }
    select {
      padding: 0.35rem var(--select-arrow-room) 0.35rem 0.4rem;
    }
  }
</style>
