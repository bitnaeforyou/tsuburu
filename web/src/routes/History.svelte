<script lang="ts">
  import { onDestroy, tick } from 'svelte'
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
  let clearButton = $state<HTMLButtonElement>()
  let cancelButton = $state<HTMLButtonElement>()
  let confirmGroup = $state<HTMLElement>()
  /// Set once "Yes, clear" is pressed: the answer is given, and neither
  /// Escape, Cancel nor a second press can change it until the clear ends.
  let clearing = $state(false)
  // A clear can answer after the screen is gone; focus then belongs to
  // whatever screen took its place.
  let destroyed = false
  onDestroy(() => (destroyed = true))

  // Escape takes back the question while focus is in it. The rest of the
  // screen stays live beside it, so an Escape meant for another control
  // (closing the language list) leaves it alone.
  $effect(() => {
    const group = confirmGroup
    if (!group) return
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      event.preventDefault()
      cancel()
    }
    group.addEventListener('keydown', onKey)
    return () => group.removeEventListener('keydown', onKey)
  })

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

  /// The question takes the place of the button that asked it, so focus
  /// would fall to the page; it goes to the safe answer instead.
  async function ask() {
    confirming = true
    await tick()
    cancelButton?.focus()
  }

  function cancel() {
    if (clearing) return
    void settle()
  }

  /// Back to the button that asked, or, once the list is cleared and that
  /// button is gone, to the page as the header's skip link does.
  async function settle() {
    confirming = false
    await tick()
    if (destroyed) return
    if (clearButton) return clearButton.focus()
    const main = document.querySelector('main')
    main?.setAttribute('tabindex', '-1')
    main?.focus()
  }

  async function clear() {
    if (clearing) return
    clearing = true
    try {
      await api.clearHistory()
      items = []
      // The covers on every other screen read from the same list.
      read.forget()
    } catch (cause) {
      error = cause
    } finally {
      clearing = false
      await settle()
    }
  }
</script>

<AppHeader active="history">
  {#snippet actions()}
    {#if items.length > 0}
      {#if confirming}
        <span
          bind:this={confirmGroup}
          class="confirm whole-words"
          role="group"
          aria-labelledby="history-confirm-question"
        >
          <span id="history-confirm-question">{t('history.confirm')}</span>
          <span class="choices">
            <!-- `aria-disabled` rather than `disabled`: a disabled button
                 drops focus to the page while the clear runs. -->
            <button aria-disabled={clearing || undefined} onclick={clear}>{t('history.confirmYes')}</button>
            <button bind:this={cancelButton} aria-disabled={clearing || undefined} onclick={cancel}>
              {t('common.cancel')}
            </button>
          </span>
        </span>
      {:else}
        <button bind:this={clearButton} onclick={ask}>{t('history.clear')}</button>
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
  /* Dimmed like the app's `button:disabled`, but through the label, the
     border and the fill rather than `opacity`, so the focus ring Cancel
     holds while the clear runs keeps its full contrast. It takes no hover or
     press look, from a pointer or from Space held down; the keyboard path is
     stopped in `clear()` and `cancel()`. */
  .choices [aria-disabled='true'] {
    /* The muted role at half, for WebKit before iOS 16.2, which drops the
       mix below; both answers take `.confirm`'s muted colour. */
    color: rgb(var(--muted-rgb) / 50%);
    color: color-mix(in srgb, currentColor 50%, transparent);
    border-color: rgb(var(--edge-rgb) / 50%);
    background-color: rgb(var(--surface-rgb) / 50%);
    pointer-events: none;
    scale: none;
  }
  /* Forced colours replace the mixed colours above with system ones. */
  @media (forced-colors: active) {
    .choices [aria-disabled='true'] {
      color: GrayText;
      border-color: GrayText;
    }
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
