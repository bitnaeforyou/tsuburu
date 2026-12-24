<script module lang="ts">
  /// Set once the reader has been told, so it is said the first time only.
  export const READ_HINT_SHOWN = 'tsuburu.readHint.shown'
  /// How often to look whether the page on screen has been read. Recognition
  /// runs beside the reader and takes a few seconds a page.
  export const POLL_MS = 5000
  /// How long to keep looking. A work whose pages carry no text never
  /// produces any, and asking for ever would be a request every few seconds
  /// for as long as the reader is open.
  const PATIENCE_MS = 3 * 60_000
  /// Newest first, so the work being read is at the top once it has text.
  const NEWEST = 5
</script>

<script lang="ts">
  import * as api from './api'
  import { t } from './i18n.svelte'
  import { keep, kept } from './kept'

  let { id }: { id: number } = $props()

  let shown = $state(false)

  function pagesOf(rows: api.Stored[], gallery: number): number {
    return rows.find((row) => row.id === gallery)?.pages ?? 0
  }

  async function readPages(gallery: number): Promise<number> {
    return pagesOf((await api.stored(false, NEWEST)).items, gallery)
  }

  // Nothing tells a reader that reading is what fills dialogue search, so
  // the first time it does, it says so - and never again.
  $effect(() => {
    const gallery = id
    if (kept(READ_HINT_SHOWN) === 'yes') return
    let stopped = false
    let timer: ReturnType<typeof setTimeout> | undefined

    async function watch() {
      const status = await api.dialogueStatus()
      if (stopped || !status.recognition || !status.settings?.read_indexing) return
      const before = await readPages(gallery)
      const until = Date.now() + PATIENCE_MS
      const next = async () => {
        if (stopped || Date.now() > until) return
        if ((await readPages(gallery)) > before && !stopped) {
          keep(READ_HINT_SHOWN, 'yes')
          shown = true
          return
        }
        timer = setTimeout(() => void next().catch(quiet), POLL_MS)
      }
      timer = setTimeout(() => void next().catch(quiet), POLL_MS)
    }

    // A hint that cannot be worked out is simply not given.
    const quiet = (cause: unknown) => console.debug('the reader hint gave up', cause)
    void watch().catch(quiet)
    return () => {
      stopped = true
      clearTimeout(timer)
    }
  })
</script>

<!-- In the page from the start: a live region has to be there before its
     text changes, or the change is not announced. -->
<p class="said" class:quiet={!shown} role="status">{shown ? t('reader.dialogueRead') : ''}</p>

<style>
  .said {
    margin: 0.5rem 0 0;
    color: var(--text);
    font-size: var(--text-sm);
    text-align: center;
  }
  .said.quiet {
    margin: 0;
  }
</style>
