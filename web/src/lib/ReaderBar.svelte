<script lang="ts">
  import { t } from './i18n.svelte'
  import { keepMarking, wraps } from './layoutMark'
  import { fitKey, fitOf, reader, step, TURNS, type Fit, type Layout } from './reader.svelte'

  /// Everything the reader can be told to do, in one row: where you are, where
  /// to go, and how the pages should sit while you get there.
  let {
    count,
    current = $bindable(0),
    onpages,
    tucked = false,
  }: {
    count: number
    current: number
    /// Asked for the wall of pages. Which page comes back is the caller's.
    onpages?: () => void
    /// Out of the way while the reader is going down the page. It slides
    /// rather than being taken out of the flow, or the pages under it would
    /// jump by its own height every time it went.
    tucked?: boolean
  } = $props()

  /// How the pages should sit is set once and then read for an hour. On a
  /// phone those controls were two of the four rows standing between opening
  /// a work and seeing its first page, so they fold away behind the word for
  /// them; on anything wider they are simply there.
  let wide = $state(true)
  let opened = $state(false)

  $effect(() => {
    // Not every place this is rendered has one; where there is none, the
    // controls are simply there, which is what a wide screen does anyway.
    if (typeof matchMedia !== 'function') return
    const roomy = matchMedia('(min-width: 641px)')
    const read = () => (wide = roomy.matches)
    read()
    roomy.addEventListener('change', read)
    return () => roomy.removeEventListener('change', read)
  })

  let choices = $state<HTMLElement>()
  $effect(() => {
    const group = choices
    if (group) return keepMarking([group], group, 'wrapped', () => wraps(group))
  })

  const settings = $derived(reader.settings)
  const rtl = $derived(settings.direction === 'rtl')

  const LAYOUTS: { value: Layout; key: 'reader.scroll' | 'reader.paged' | 'reader.spread' }[] = [
    { value: 'scroll', key: 'reader.scroll' },
    { value: 'page', key: 'reader.paged' },
    { value: 'spread', key: 'reader.spread' },
  ]

  const FITS: { value: Fit; key: 'reader.fitWidth' | 'reader.fitHeight' | 'reader.fitContain' | 'reader.fitOriginal' }[] = [
    { value: 'width', key: 'reader.fitWidth' },
    { value: 'height', key: 'reader.fitHeight' },
    { value: 'contain', key: 'reader.fitContain' },
    { value: 'original', key: 'reader.fitOriginal' },
  ]

  function move(forward: boolean) {
    current = step(current, forward, count, settings.layout, settings.coverAlone)
  }
</script>

<div class="bar" class:tucked>
  <div class="turn" class:rtl>
    <button onclick={() => move(false)} disabled={current === 0} title={t('gallery.previous')}>
      <span class="arrow" aria-hidden="true">{rtl ? '→' : '←'}</span>
      <span class="word">{t('gallery.previous')}</span>
    </button>
    <input
      class="scrub"
      type="range"
      min="0"
      max={Math.max(count - 1, 0)}
      value={current}
      dir={rtl ? 'rtl' : 'ltr'}
      aria-label={t('common.page', { n: current + 1 })}
      oninput={(event) => (current = Number(event.currentTarget.value))}
    />
    <button onclick={() => move(true)} disabled={current >= count - 1} title={t('gallery.next')}>
      <span class="word">{t('gallery.next')}</span>
      <span class="arrow" aria-hidden="true">{rtl ? '←' : '→'}</span>
    </button>
  </div>

  <details class="tune" open={wide || opened} ontoggle={(e) => (opened = e.currentTarget.open)}>
    <summary>{t('reader.surface')}</summary>
    <div class="set">
    {#if onpages}
      <button class="wide" onclick={onpages}>{t('reader.pages')}</button>
    {/if}

    <div bind:this={choices} class="group" role="group" aria-label={t('reader.layout')}>
      {#each LAYOUTS as option (option.value)}
        <button
          class:on={settings.layout === option.value}
          aria-pressed={settings.layout === option.value}
          onclick={() => reader.set('layout', option.value)}
        >
          {t(option.key)}
        </button>
      {/each}
    </div>

    <button
      class="wide"
      onclick={() => reader.set('direction', rtl ? 'ltr' : 'rtl')}
      title={t('reader.direction')}
      aria-label={t('reader.direction')}
    >
      {rtl ? t('reader.rtl') : t('reader.ltr')}
    </button>

    <label class="pick">
      <span class="sr-only">{t('reader.fit')}</span>
      <select
        value={fitOf(settings)}
        onchange={(event) =>
          reader.set(fitKey(settings.layout), event.currentTarget.value as Fit)}
      >
        {#each FITS as option (option.value)}
          <option value={option.value}>{t(option.key)}</option>
        {/each}
      </select>
    </label>

    {#if settings.layout !== 'scroll'}
      <label class="pick">
        <span class="sr-only">{t('reader.autoTurn')}</span>
        <select
          value={settings.autoTurn}
          onchange={(event) => reader.set('autoTurn', Number(event.currentTarget.value))}
        >
          {#each TURNS as every (every)}
            <option value={every}>
              {every === 0 ? t('reader.autoTurnOff') : t('reader.autoTurnEvery', { n: every })}
            </option>
          {/each}
        </select>
      </label>
    {/if}

    {#if settings.layout === 'spread'}
      <label class="check">
        <input
          type="checkbox"
          checked={settings.coverAlone}
          onchange={(event) => reader.set('coverAlone', event.currentTarget.checked)}
        />
        {t('reader.coverAlone')}
      </label>
    {/if}
    </div>
  </details>
</div>

<style>
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem 1rem;
    /* Scrolling reading is all scroll, so the controls have to come with you;
       `--chrome` is how tall the header above them is. */
    position: sticky;
    top: calc(var(--chrome) + var(--safe-top));
    z-index: 1;
    transition: transform 160ms ease-out;
  }
  .bar.tucked {
    /* The header above it goes at the same time, so it clears both. */
    transform: translateY(calc(-100% - var(--chrome) - var(--safe-top)));
    background: var(--bg);
    padding: 0.5rem 0;
    margin-bottom: 0.1rem;
  }

  .turn {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    flex: 1 1 18rem;
    /* On a wide screen a scrubber the width of the window puts the two
       buttons an arm apart. */
    max-width: 34rem;
    min-width: 0;
  }
  .turn.rtl {
    flex-direction: row-reverse;
  }
  /* Android WebView text zoom enlarges glyphs but leaves rem lengths and
     the `em` of a media query alone, so no breakpoint sees it coming: the
     word gives way to an ellipsis before the row can scroll, and the arrow,
     about an em wide at the default text size, has room. Under text zoom an
     `em` here may stay at the unzoomed size while the glyph grows; the 44px
     floor where touched still leaves about 20px for it. The word stays the
     button's name. */
  .turn button {
    --pad: 0.6rem;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.3em;
    flex: 0 1 auto;
    min-inline-size: calc(1.25em + 2 * var(--pad) + 2px);
    white-space: nowrap;
    font-size: var(--text-sm);
    padding: 0.25rem var(--pad);
  }
  .turn .arrow {
    flex: none;
  }
  .turn .word {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .scrub {
    flex: 1;
    min-width: 4rem;
    accent-color: var(--accent);
  }

  .set {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
  }

  /* On a desktop the fold is not a fold: the controls are simply in the bar,
     and the word that would open them is not drawn. */
  .tune > summary {
    display: none;
  }

  /* At 200% text zoom the three choices, whole words in Japanese, were
     400px wide on a 360px phone: they go to a second row when they must. */
  .group {
    display: flex;
    flex-wrap: wrap;
    max-inline-size: 100%;
  }
  .group button {
    font-size: var(--text-sm);
    padding: 0.25rem 0.6rem;
    border-radius: 0;
    margin-inline-start: -1px;
  }
  .group button:first-child {
    border-start-start-radius: var(--radius);
    border-end-start-radius: var(--radius);
    margin-inline-start: 0;
  }
  .group button:last-child {
    border-start-end-radius: var(--radius);
    border-end-end-radius: var(--radius);
  }
  /* Set by `keepMarking` once the choices go to a second row (Japanese at
     180-200% text zoom on a phone), where joined edges and end corners
     would no longer line up: each choice stands on its own instead. */
  .group:global(.wrapped) {
    gap: 0.25rem;
  }
  .group:global(.wrapped) button {
    margin-inline-start: 0;
    border-radius: var(--radius);
  }
  /* Pressed, not merely blue: colour on its own is the one cue somebody who
     does not separate these hues has nothing of. The rest of the project's
     toggles swap a symbol or a label; this one has neither to swap, so the
     surface says it instead. */
  .group button.on {
    color: var(--accent);
    border-color: var(--accent);
    background: var(--raised);
    font-weight: 500;
    z-index: 1;
  }

  .wide,
  select {
    font-size: var(--text-sm);
    padding: 0.25rem 0.6rem;
  }
  select {
    padding-right: var(--select-arrow-room);
    font-family: inherit;
    color: var(--text);
    background-color: var(--bg);
    border: 1px solid var(--edge);
    border-radius: var(--radius);
  }

  .check {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  /* A wrapping label would otherwise take its share of the squeeze out of
     the box and leave it narrower than it is tall. */
  .check input {
    flex: none;
  }

  /* Everything here is pressed with a thumb on a phone, so it is bigger, and
     the scrubber gets the whole width rather than sharing it. */
  @media (max-width: 640px) {
    .bar {
      gap: 0.45rem 0.6rem;
    }
    .turn {
      flex: 1 1 100%;
      max-width: none;
    }

    .tune {
      flex: 1 1 100%;
    }
    .tune > summary {
      display: list-item;
      list-style-position: inside;
      cursor: pointer;
      color: var(--muted);
      font-size: var(--text-md);
      padding: 0.5rem 0;
    }
    .tune[open] > summary {
      margin-bottom: 0.4rem;
    }
    .turn button,
    .group button,
    .wide {
      --pad: 0.7rem;
      font-size: var(--text-md);
      padding: 0.45rem var(--pad);
    }
    /* Anything below 16px zooms the page when iOS opens it. */
    select {
      font-size: var(--text-base);
      padding: 0.45rem var(--select-arrow-room) 0.45rem 0.7rem;
    }
    .scrub {
      height: 1.75rem;
    }
    .check {
      font-size: var(--text-md);
    }
  }

  /* The owner's 44px rule for what a thumb presses, on a phone held
     sideways and on a tablet too. 2.75rem alone is 33px under a 12px
     default font. */
  @media (max-width: 640px), (pointer: coarse) {
    .turn button,
    .group button,
    .wide,
    select {
      min-inline-size: max(2.75rem, 44px);
      min-block-size: max(2.75rem, 44px);
    }
    .turn button {
      min-inline-size: max(2.75rem, 44px, calc(1.25em + 2 * var(--pad) + 2px));
    }
  }

  /* An `em` in a media query is the reader's default font size, so this is
     a row narrow for its text: 288px at 16px, 360px at 20px, 432px at 24px.
     Both words and a scrubber no longer fit on one line there, so previous
     and next say it by their arrows alone; ← and → have no emoji form, and
     the words stay for screen readers and in the tooltip. */
  @media (max-width: 18em) {
    .turn .word {
      position: absolute;
      width: 1px;
      height: 1px;
      margin: -1px;
      overflow: hidden;
      clip-path: inset(50%);
      white-space: nowrap;
    }
    .turn button {
      --pad: 0.4rem;
      min-inline-size: max(44px, calc(1.25em + 2 * var(--pad) + 2px));
    }
    /* The layout choices were 352px wide in Japanese at 24px; they share
       the row instead, and a word that still does not fit breaks. */
    .group {
      flex: 1 1 100%;
    }
    .group button {
      flex: 1 1 auto;
      min-inline-size: 44px;
      font-size: var(--text-sm);
      padding-inline: 0.4rem;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .bar {
      transition: none;
    }
  }
</style>
