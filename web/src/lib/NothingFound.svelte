<script lang="ts">
  import type { Term } from './api'
  import { kindName, languageName, t, type Key } from './i18n.svelte'
  import { unpickedFilters } from './preferences'
  import { toSearch, type SearchState } from './router'

  /// Ways on from a search that found nothing: the tag the reader likely
  /// meant, and the same search without a filter they did not set for it.
  /// Both are links the reader follows; nothing here searches on its own.
  let { params, terms }: { params: SearchState; terms: Term[] } = $props()

  /// The query with one typed word put in place of another.
  function swapped(from: string, to: string): string {
    return params.query
      .split(/\s+/)
      .map((word) => (word === from ? to : word))
      .join(' ')
  }

  const meant = $derived(
    terms.flatMap((term) =>
      term.meant
        ? [{ word: term.meant, query: swapped(term.input, `${term.excluded ? '-' : ''}${term.meant}`) }]
        : [],
    ),
  )

  const unpicked = $derived(unpickedFilters(params))
  const widen = $derived.by((): { label: Key; to: string } | null => {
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
      <p>
        {#if unpicked.includes('language')}
          <span>{t('search.onlyLanguage', { language: languageName(params.language) })}</span>
        {/if}
        {#if unpicked.includes('kind')}
          <span>{t('search.onlyKind', { kind: kindName(params.kind) })}</span>
        {/if}
        <a href={widen.to}>{t(widen.label)}</a>
      </p>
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
