<script module lang="ts">
  /// Set once the reader has been told, so it is said the first time only.
  export const READ_HINT_SHOWN = 'tsuburu.readHint.shown'
  /// How long the line stays over the page. It says something worth knowing
  /// once, not something to act on, so it gets out of the way by itself.
  export const SHOWN_MS = 8000
  /// Set for the rest of the visit once the status says the hint cannot be
  /// due here, so a device that never reads pages is not asked on every
  /// reader open: on a desktop each ask can cost a hitomi request.
  const NOT_DUE = 'tsuburu.readHint.notDue'
</script>

<script lang="ts">
  import * as api from './api'
  import { t } from './i18n.svelte'
  import { keep, kept, keepThisVisit, keptThisVisit } from './kept'

  /// Already said on an earlier visit, or known not to apply on this one:
  /// nothing to watch, nothing to render.
  const said = kept(READ_HINT_SHOWN) === 'yes' || keptThisVisit(NOT_DUE) === 'yes'
  let shown = $state(false)

  // Nothing tells a reader that reading is what fills dialogue search, so
  // the first reader screen where it does says so - and none after it.
  //
  // One status read on the way in and nothing after: whether one particular
  // page has been filed yet is only answered by scanning the whole store,
  // which is not worth doing beside a reader loading images. Once per
  // reader, not per work: moving to the next work inside the 8 s would
  // otherwise cut the line short after it was spent.
  $effect(() => {
    if (said) return
    let stopped = false
    let timer: ReturnType<typeof setTimeout> | undefined

    // Spent only when it can be seen: a window in the background has nobody
    // to tell.
    const show = () => {
      if (stopped || document.visibilityState !== 'visible') return
      document.removeEventListener('visibilitychange', show)
      keep(READ_HINT_SHOWN, 'yes')
      shown = true
      timer = setTimeout(() => (shown = false), SHOWN_MS)
    }

    api
      .dialogueStatus()
      .then((status) => {
        if (!status.recognition || !status.settings?.read_indexing) {
          keepThisVisit(NOT_DUE, 'yes')
          return
        }
        if (stopped) return
        if (document.visibilityState === 'visible') show()
        else document.addEventListener('visibilitychange', show)
      })
      // A hint that cannot be worked out is simply not given.
      .catch((cause: unknown) => console.debug('the reader hint gave up', cause))

    return () => {
      stopped = true
      clearTimeout(timer)
      document.removeEventListener('visibilitychange', show)
    }
  })
</script>

<!-- Fixed over the reader rather than in its flow, so saying it never moves
     the page being read, and it is on screen in every layout. The live region
     is there from the start, as a region has to be before its text changes
     or the change is not announced, and it takes no room: the line is put in
     it and taken out, so nothing on the page, the line included, moves. -->
{#if !said}
  <div class="live" role="status">
    {#if shown}<p>{t('reader.dialogueRead')}</p>{/if}
  </div>
{/if}

<style>
  .live {
    position: fixed;
    inset-inline: 0;
    bottom: calc(1rem + var(--safe-bottom));
    z-index: 7;
    height: 0;
    /* Taps on the page under it still turn the page. */
    pointer-events: none;
  }
  p {
    position: absolute;
    inset-inline: 0;
    bottom: 0;
    width: fit-content;
    max-width: min(32rem, calc(100% - 2 * var(--gutter)));
    margin: 0 auto;
    padding: 0.5rem 0.9rem;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    font-size: var(--text-sm);
    text-align: center;
    text-wrap: pretty;
  }
</style>
