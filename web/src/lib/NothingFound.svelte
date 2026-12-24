<script module lang="ts">
  import { kindName, languageName, t, type Key } from './i18n.svelte'
  import { unpickedFilters } from './preferences'
  import type { SearchState } from './router'

  /// The filters that narrowed a search the reader did not set for it, said
  /// as sentences. The status line that reports the empty result carries
  /// them, so they are read out with it; this component only links on.
  export function unpickedSaid(params: SearchState): string {
    const unpicked = unpickedFilters(params)
    const said: string[] = []
    if (unpicked.includes('language')) {
      said.push(t('search.onlyLanguage', { language: languageName(params.language) }))
    }
    if (unpicked.includes('kind')) said.push(t('search.onlyKind', { kind: kindName(params.kind) }))
    return said.join(' ')
  }
</script>

<script lang="ts">
  import type { Term } from './api'
  import { swapped, toSearch } from './router'

  /// Ways on from a search that found nothing: the tag the reader likely
  /// meant, and the same search without a filter they did not set for it.
  /// Both are links the reader follows; nothing here searches on its own.
  let { params, terms }: { params: SearchState; terms: Term[] } = $props()

  /// One offer per suggested tag, which swaps every term it was offered
  /// for: the same typo twice, or two typos of one tag, would otherwise be
  /// two links that each lead to a page still holding the other typo.
  const meant = $derived.by(() => {
    const offers = new Map<string, string>()
    for (const term of terms) {
      if (!term.meant) continue
      const query = offers.get(term.meant) ?? params.query
      offers.set(term.meant, swapped(query, term.input, term.meant))
    }
    return [...offers].map(([word, query]) => ({ word, query }))
  })

  const widen = $derived.by((): { label: Key; to: string } | null => {
    const unpicked = unpickedFilters(params)
    const language = unpicked.includes('language')
    const kind = unpicked.includes('kind')
    if (!language && !kind) return null
    const label: Key =
      language && kind ? 'search.allLanguagesKinds' : language ? 'search.allLanguages' : 'search.allKinds'
    const to = toSearch({
      ...params,
      ...(language ? { language: 'all' } : {}),
      ...(kind ? { kind: 'all' } : {}),
    })
    return { label, to }
  })

  /// The sentence around a suggestion, split where the suggestion goes so it
  /// can be a link inside it in every language's word order.
  const [before, after] = $derived(t('search.didYouMean').split('{word}'))
</script>

{#if meant.length || widen}
  <div class="ways">
    {#each meant as offer (offer.word)}
      <p>{before}<a href={toSearch({ ...params, query: offer.query })}>{offer.word}</a>{after}</p>
    {/each}
    {#if widen}
      <p><a href={widen.to}>{t(widen.label)}</a></p>
    {/if}
  </div>
{/if}

<style>
  .ways {
    margin: 0 0 1rem;
  }
  p {
    margin: 0 0 0.35rem;
    color: var(--muted);
    font-size: var(--text-md);
    max-width: 68ch;
    text-wrap: pretty;
  }
</style>
