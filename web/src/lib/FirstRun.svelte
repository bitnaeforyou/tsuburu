<script lang="ts">
  import { i18n, t } from './i18n.svelte'
  import { endFirstRun, examples, firstRunOver } from './firstRun'
  import { read } from './library.svelte'
  import { byTouch } from './reader.svelte'
  import { recent } from './recent'

  let {
    onpick,
    /// Told once the strip is closed, so focus can go somewhere useful rather
    /// than falling back to the top of the page with the button it was on.
    onclose,
    /// Whether pages opened here are read for dialogue. Where they are not
    /// (a phone, or reading switched off), saying so would be a promise the
    /// app does not keep.
    readsPages = false,
    /// Whether `readsPages` has been worked out yet. Until it has, the
    /// sentence that depends on it holds its place unseen, as most desktops
    /// will say it - but not on a touch screen, which does not read pages,
    /// so a phone's strip is never held taller than it ends up.
    pagesKnown = true,
  }: {
    onpick: (query: string) => void
    onclose?: () => void
    readsPages?: boolean
    pagesKnown?: boolean
  } = $props()

  let over = $state(firstRunOver())

  $effect(() => {
    void read.load()
  })

  // Read once: the recent searches are not reactive, and they only grow by a
  // search, which ends the first run anyway.
  const searchedBefore = recent().length > 0
  const due = $derived(!over && !searchedBefore)
  const shown = $derived(due && read.known && read.entries.size === 0)
  /// Held, unseen, while the history answers, so the strip appearing does
  /// not push down a feed already drawn under it. The status is waited for
  /// by its one sentence only: on a desktop it can take a hitomi request.
  const held = $derived(due && !read.known)
  const sentenceHeld = $derived(!readsPages && !pagesKnown && !byTouch.is)

  // A reader who has read before is not new: put the strip away for good,
  // so the space is not held for them on the next start either.
  $effect(() => {
    if (due && read.known && read.entries.size > 0) {
      endFirstRun()
      over = true
    }
  })

  function close() {
    endFirstRun()
    over = true
    onclose?.()
  }
</script>

{#if shown || held}
  <section
    class="first"
    class:held
    aria-labelledby="first-run-try"
    aria-hidden={held ? 'true' : undefined}
    inert={held}
  >
    <div class="row">
      <span id="first-run-try" class="lead">{t('firstRun.try')}</span>
      {#each examples(i18n.locale) as example (example.query)}
        <button class="chip" onclick={() => onpick(example.query)}>{example.shown}</button>
      {/each}
      <button class="close" onclick={close}>{t('firstRun.close')}</button>
    </div>
    <p>
      <span>{t('firstRun.paste')}</span>
      {#if readsPages}
        <span>{t('firstRun.dialogue')}</span>
      {:else if sentenceHeld}
        <span class="placeholder" aria-hidden="true">{t('firstRun.dialogue')}</span>
      {/if}
    </p>
  </section>
{/if}

<style>
  .first {
    margin: 0 0 1rem;
    padding: 0.7rem 0.9rem;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
  }
  .lead {
    color: var(--muted);
    font-size: var(--text-md);
    margin-inline-end: 0.2rem;
  }
  .chip {
    font-size: var(--text-md);
    padding: 0.3rem 0.75rem;
    border-radius: 999px;
  }
  @media (max-width: 640px) {
    /* The phone size of everything else that is pressed. */
    .chip {
      min-height: 2.75rem;
      padding: 0.55rem 0.9rem;
    }
  }
  .held,
  .placeholder {
    visibility: hidden;
  }
  /* Quiet, at the far end: the examples are the point, not putting them away. */
  .close {
    margin-inline-start: auto;
    font-size: var(--text-md);
    color: var(--muted);
    background: transparent;
    border-color: transparent;
  }
  @media (hover: hover) {
    .close:hover:not(:disabled) {
      color: var(--text);
      background: var(--raised);
      border-color: transparent;
    }
  }
  p {
    margin: 0.45rem 0 0;
    color: var(--muted);
    font-size: var(--text-sm);
    max-width: 68ch;
    text-wrap: pretty;
  }
</style>
