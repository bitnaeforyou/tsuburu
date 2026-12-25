<script lang="ts">
  import { ApiError } from './api'
  import { MESSAGES, t, type Key } from './i18n.svelte'

  // `unreached` is what an unnamed network failure means where this note is
  // shown: a screen that asked something other than hitomi says so.
  let {
    error,
    onretry,
    unreached = 'error.network',
  }: { error: unknown; onretry?: () => void; unreached?: Key } = $props()

  // 사이트가 바뀐 것과 연결이 안 되는 것은 사용자가 할 일이 다르다.
  const formatChanged = $derived(error instanceof ApiError && error.kind === 'format_changed')
  // The server writes its detail in English. The sentence above it is the
  // reader's own language, so every error says something they can act on.
  const KINDS: Record<string, Key> = $derived({
    network: unreached,
    storage: 'error.storage',
    bad_request: 'error.badRequest',
    unsupported: 'error.unsupported',
  })
  // A named failure says what to do about it; otherwise the kind says what
  // kind of thing went wrong.
  const explanation = $derived.by(() => {
    if (!(error instanceof ApiError) || formatChanged) return null
    const named = error.code ? (`error.code.${error.code}` as Key) : null
    if (named && named in MESSAGES) return t(named)
    return KINDS[error.kind] ? t(KINDS[error.kind]) : null
  })
  const detail = $derived(error instanceof Error ? error.message : String(error))
</script>

<div class="note" class:stale={formatChanged}>
  <!-- Something failed where the reader was not looking; a screen reader is
       told at once rather than on the next thing they touch. Only what to
       know is in the alert: opening the details or a retry changing would
       otherwise have the whole of it read out again. -->
  <div role="alert">
    <strong>
      {formatChanged ? t('error.changed') : t('error.generic')}
    </strong>
    {#if formatChanged}
      <p>{t('error.changedHint')}</p>
    {:else if explanation}
      <p>{explanation}</p>
    {:else}
      <p>{detail}</p>
    {/if}
  </div>
  <!-- The server's English is a diagnostic, for a bug report or the command
       line, not something a reader has to get through to know what to do. -->
  {#if formatChanged || explanation}
    <details class="muted">
      <summary>{t('error.details')}</summary>
      <p lang="en">{detail}</p>
    </details>
  {/if}
  {#if onretry && !formatChanged}
    <button onclick={onretry}>{t('common.retry')}</button>
  {/if}
</div>

<style>
  .note {
    border: 1px solid var(--line);
    border-inline-start: 3px solid var(--danger);
    border-radius: var(--radius);
    background: var(--surface);
    padding: 1rem;
    margin: 1rem 0;
  }
  p { margin: 0.4rem 0; }
  .muted { color: var(--muted); font-size: var(--text-md); }
  details { margin: 0.4rem 0; }
  /* A tap target, not one line of small text: 2.75rem is 44px at the
     default size. Still a list item, so the disclosure triangle stays. */
  summary {
    cursor: pointer;
    width: fit-content;
    box-sizing: border-box;
    min-height: 2.75rem;
    padding-block: 0.6rem;
    padding-inline-end: 0.75rem;
  }
</style>
