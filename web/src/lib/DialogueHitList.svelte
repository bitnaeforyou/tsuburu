<script lang="ts">
  import { untrack } from 'svelte'
  import * as api from './api'
  import * as cards from './cards.svelte'
  import type { DialogueHit } from './api'
  import { contentTag, kindName, languageName, t } from './i18n.svelte'
  import { toGallery } from './router'
  import KeptMark from './KeptMark.svelte'
  import CopyNumber from './CopyNumber.svelte'

  /// A line that was found, and the work it was found in. The line is the
  /// answer, so it is what the row is mostly made of; the cover and the title
  /// are there to say which book it came out of.
  ///
  /// What it looks up is kept for as long as the list is, so the caller
  /// builds a new one per search rather than letting one accumulate every
  /// work the reader has ever searched past.
  let { hits }: { hits: DialogueHit[] } = $props()

  // Cards already looked up are there from the first draw, so a list put
  // back after going back to it has its rows at their full height at once.
  let known = $state(
    new Map<number, api.Card | null>(
      untrack(() =>
        hits.flatMap((hit): [number, api.Card][] => {
          const cached = cards.peek(hit.gallery_id)
          return cached ? [[hit.gallery_id, cached]] : []
        }),
      ),
    ),
  )

  /// How many of a work's other pages are linked before the rest are only
  /// counted: a word like "오빠" is on most of the pages of most works.
  const SHOWN = 12

  const keyOf = (hit: DialogueHit) => `${hit.gallery_id}:${hit.page}`

  /// hitomi carries the same doujin many times over, under a different number
  /// each time. Two hits with the same title and the same number of pages are
  /// the same book, and one row is what the reader wants to see.
  const shown = $derived.by(() => {
    const seen = new Map<string, { hit: DialogueHit; copies: number }>()
    for (const hit of hits) {
      const card = known.get(hit.gallery_id)
      // Until the card arrives there is nothing to compare it by, so it
      // stands on its own rather than being folded into the wrong book.
      const same = card?.title ? `${card.title}|${card.pages}` : `id:${hit.gallery_id}`
      const already = seen.get(same)
      if (already) already.copies += 1
      else seen.set(same, { hit, copies: 1 })
    }
    return [...seen.values()]
  })

  /// Which ids have been asked for, kept outside the reactive map: the
  /// effect below reads it to decide, and writes the map - reading the map
  /// as well made every answer re-run the effect over the whole page.
  let asked = new Set<number>()

  // One request for the page of results rather than one per row.
  $effect(() => {
    for (const hit of hits) {
      if (asked.has(hit.gallery_id)) continue
      asked.add(hit.gallery_id)
      void cards
        .card(hit.gallery_id)
        .then((card) => (known = new Map(known).set(hit.gallery_id, card)))
        .catch(() => {})
    }
  })


</script>

<ul class="hits">
  {#each shown as { hit, copies } (keyOf(hit))}
    {@const card = known.get(hit.gallery_id)}
    <li>
      <div class="row">
        <!-- The cover and the work's number under it. The number copies
             itself, so it cannot be inside the link the rest of the row
             is: the cover is a link of its own to the same place, kept out
             of the tab order so the row is still one stop. -->
        <div class="side">
          <a class="thumb" href={toGallery(hit.gallery_id, hit.page)} tabindex="-1" aria-hidden="true">
            {#if card?.thumbnail}
              <img src={card.thumbnail} alt="" loading="lazy" decoding="async" />
            {/if}
            <KeptMark id={hit.gallery_id} />
          </a>
          <CopyNumber id={hit.gallery_id} label={String(hit.gallery_id)} done="✓" />
        </div>

        <a class="body" href={toGallery(hit.gallery_id, hit.page)}>
          <strong class="title content-lang" lang={contentTag(card?.title, card?.language)}>{card?.title ?? `#${hit.gallery_id}`}</strong>

          {#if card}
            <span class="meta whole-words">
              {#if card.artists.length}{card.artists.join(', ')} &middot; {/if}
              {t('common.pages', { n: card.pages })}
              {#if card.language}&middot; {languageName(card.language)}{/if}
              {#if card.kind}&middot; {kindName(card.kind)}{/if}
              {#if copies > 1}
                <span class="badge" title={t('dialogue.uploads')}>&times;{copies}</span>
              {/if}
            </span>
          {/if}

          <!-- The line is why this work is in the list, not what the list is
               of: it goes underneath, in its own voice. -->
          <span class="found">
            <span class="at">
              {t('common.page', { n: hit.page + 1 })}
              {#if hit.exact}
                <span class="badge">{t('dialogue.exact')}</span>
              {:else}
                <span class="badge fuzzy">{Math.round(hit.score * 100)}%</span>
              {/if}
              {#if hit.also?.length}
                <span class="badge fuzzy" title={hit.also.join(', ')}>
                  {hit.also.length > 1
                    ? t('dialogue.copies', { n: hit.also.length })
                    : t('dialogue.copy', { n: hit.also.length })}
                </span>
              {/if}
            </span>
            <q class="content-lang" lang={contentTag(hit.snippet.join(' / '), card?.language)}>{hit.snippet.join(' / ')}</q>
          </span>
        </a>
      </div>
      {#if hit.elsewhere?.length}
        <!-- Beside the row rather than in it: the row is one link, to the
             page above, and a link cannot hold others. -->
        <p class="elsewhere">
          <span>{t('dialogue.elsewhere', { n: hit.elsewhere.length })}</span>
          {#each hit.elsewhere.slice(0, SHOWN) as page (page)}
            <a href={toGallery(hit.gallery_id, page)}>{t('common.page', { n: page + 1 })}</a>
          {/each}
          {#if hit.elsewhere.length > SHOWN}
            <span>{t('dialogue.elsewhereMore', { n: hit.elsewhere.length - SHOWN })}</span>
          {/if}
        </p>
      {/if}
    </li>
  {/each}
</ul>

<style>
  .hits {
    list-style: none;
    padding: 0;
    margin: 0;
    display: grid;
    gap: 0.5rem;
  }

  .hits > li {
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    overflow: hidden;
    /* A page of results is a lot of covers; only the visible ones are drawn. */
    content-visibility: auto;
    contain-intrinsic-size: auto 96px;
  }
  /* While a list is put back after going back to it (see `place.ts`). */
  :global(html.placing) .hits > li {
    content-visibility: visible;
  }

  .row {
    display: grid;
    grid-template-columns: 64px 1fr;
    gap: 0.8rem;
    padding: 0.6rem 0.75rem;
  }
  .side {
    display: grid;
    gap: 0.3rem;
    align-content: start;
  }
  /* The number reads as a caption to the cover until it is pressed. */
  .side :global(.copy) {
    padding: 0.1rem 0;
    border: 0;
    background: none;
    color: var(--muted);
    font-size: 0.6875rem;
    justify-items: center;
    text-decoration: underline dotted;
    text-underline-offset: 0.2em;
  }
  .row:hover {
    background: rgb(var(--accent-rgb) / 7%);
  }

  .thumb {
    position: relative;
    display: block;
    aspect-ratio: 3 / 4;
    background: var(--bg);
    border: 1px solid var(--image-edge);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .body {
    text-decoration: none;
    color: inherit;
    min-width: 0;
    display: grid;
    gap: 0.25rem;
    align-content: start;
  }

  /* The work is what the row is about, so it is what the row says first. */
  .title {
    font-weight: 600;
    font-size: var(--text-md);
    line-height: 1.35;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .meta {
    font-size: var(--text-sm);
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  /* Under the quotation, lined up with it. */
  .elsewhere {
    margin: 0;
    padding: 0 0.75rem 0.6rem calc(0.75rem + 64px + 0.8rem);
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.3rem;
    font-size: var(--text-xs);
    color: var(--muted);
  }
  .elsewhere a {
    padding: 0.25rem 0.5rem;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--bg);
    color: var(--text);
    text-decoration: none;
    font-variant-numeric: tabular-nums;
  }
  .elsewhere a:hover {
    border-color: var(--accent);
  }

  .found {
    display: block;
    margin-top: 0.15rem;
    padding-inline-start: 0.6rem;
    border-inline-start: 2px solid var(--line);
    /* A quotation that runs the width of an ultrawide stops being one. */
    max-width: 72ch;
  }
  .at {
    font-size: var(--text-xs);
    color: var(--muted);
  }
  .found q {
    display: block;
    font-size: var(--text-sm);
    line-height: 1.4;
    color: var(--muted);
    quotes: '“' '”';
    overflow-wrap: anywhere;
    /* A found line is a sentence, not a label: no single word left alone
       on the last line of it. */
    text-wrap: pretty;
  }
  .row:hover .found q {
    color: var(--text);
  }

  .badge {
    border: 1px solid var(--line);
    border-radius: 999px;
    padding: 0 0.4rem;
    margin-inline-start: 0.3rem;
    font-variant-numeric: tabular-nums;
  }
  .badge.fuzzy {
    color: var(--accent);
    border-color: rgb(var(--accent-rgb) / 40%);
  }


  @media (max-width: 640px) {
    .row {
      grid-template-columns: 52px 1fr;
      gap: 0.6rem;
      padding: 0.55rem 0.6rem;
    }
    .title {
      white-space: normal;
      display: -webkit-box;
      -webkit-line-clamp: 2;
      line-clamp: 2;
      -webkit-box-orient: vertical;
    }
    .meta {
      white-space: normal;
    }
  }
</style>
