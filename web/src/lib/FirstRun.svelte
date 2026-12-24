<script lang="ts">
  import { i18n, t } from './i18n.svelte'
  import { endFirstRun, examples, firstRunOver } from './firstRun'
  import { read } from './library.svelte'
  import { recent } from './recent'

  let {
    onpick,
    /// Whether pages opened here are read for dialogue. Where they are not
    /// (a phone, or reading switched off), saying so would be a promise the
    /// app does not keep.
    readsPages = false,
  }: { onpick: (query: string) => void; readsPages?: boolean } = $props()

  let over = $state(firstRunOver())

  $effect(() => {
    void read.load()
  })

  // Read once: the recent searches are not reactive, and they only grow by a
  // search, which ends the first run anyway.
  const searchedBefore = recent().length > 0
  const shown = $derived(!over && !searchedBefore && read.known && read.entries.size === 0)

  function close() {
    endFirstRun()
    over = true
  }
</script>

{#if shown}
  <section class="first" aria-labelledby="first-run-try">
    <div class="row">
      <span id="first-run-try" class="lead">{t('firstRun.try')}</span>
      {#each examples(i18n.locale) as example (example.query)}
        <button class="chip" onclick={() => onpick(example.query)}>{example.shown}</button>
      {/each}
      <button class="close" onclick={close}>{t('firstRun.close')}</button>
    </div>
    <p>
      <span>{t('firstRun.paste')}</span>
      {#if readsPages}<span>{t('firstRun.dialogue')}</span>{/if}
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
