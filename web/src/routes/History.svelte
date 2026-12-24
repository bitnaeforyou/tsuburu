<script lang="ts">
  import * as api from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { library, read } from '../lib/library.svelte'
  import Card from '../lib/Card.svelte'
  import Grid from '../lib/Grid.svelte'
  import AppHeader from '../lib/AppHeader.svelte'
  import ErrorNote from '../lib/ErrorNote.svelte'
  import { keepScroll } from '../lib/keepScroll.svelte'

  let items = $state<api.HistoryEntry[]>([])
  let error = $state<unknown>(null)
  let loading = $state(true)
  let confirming = $state(false)

  // Coming back out of a work should land where the list was left.
  $effect(() => keepScroll('history', () => items.length > 0))

  $effect(() => {
    void load()
  })

  async function load() {
    loading = true
    error = null
    try {
      const [{ items: entries }] = await Promise.all([api.history(), library.load()])
      items = entries
    } catch (cause) {
      error = cause
    } finally {
      loading = false
    }
  }

  async function clear() {
    try {
      await api.clearHistory()
      items = []
      // The covers on every other screen read from the same list.
      read.forget()
    } catch (cause) {
      error = cause
    } finally {
      confirming = false
    }
  }
</script>

<AppHeader active="history">
  {#snippet actions()}
    {#if items.length > 0}
      {#if confirming}
        <span class="confirm whole-words">
          {t('history.confirm')}
          <span class="choices">
            <button onclick={clear}>{t('history.confirmYes')}</button>
            <button onclick={() => (confirming = false)}>{t('common.cancel')}</button>
          </span>
        </span>
      {:else}
        <button onclick={() => (confirming = true)}>{t('history.clear')}</button>
      {/if}
    {/if}
  {/snippet}
</AppHeader>

<main>
  <h1>{t('nav.history')}</h1>
  {#if error}
    <ErrorNote {error} onretry={load} />
  {:else if loading}
    <p class="count">{t('common.loading')}</p>
  {:else if items.length === 0}
    <p class="count">{t('history.empty')}</p>
  {:else}
    <p class="count">{t('history.count', { n: items.length })}</p>
    <Grid>
      {#each items as item (item.id)}
        <Card
          id={item.id}
          preset={item}
          progress={{ page: item.last_page, pages: item.pages }}
        />
      {/each}
    </Grid>
  {/if}
</main>

<style>
  h1 {
    margin: 0.25rem 0 1rem;
  }
  /* Wraps so that where the row runs short the question takes a line of its
     own instead of pushing the buttons past the edge; the two answers stay
     together on the next. It only wraps on a phone, where the header's
     actions sit at the left, so both lines start there too. */
  .confirm {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    align-items: center;
    color: var(--muted);
    font-size: var(--text-md);
  }
  .choices {
    display: flex;
    gap: 0.5rem;
    align-items: center;
  }
  main {
    max-width: var(--page);
    margin-inline: auto;
    padding: 1rem var(--gutter);
  }
  .count {
    color: var(--muted);
    margin: 0 0 1rem;
  }
</style>
