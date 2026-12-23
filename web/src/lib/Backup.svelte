<script lang="ts">
  import * as api from './api'
  import { t } from './i18n.svelte'
  import { library } from './library.svelte'
  import { checkSize, gather, nameFor, NotABackup, restore, TooBig, unpack } from './backup'
  import { takeIn } from './traces'

  /// Taking what this machine remembers to another one, and back.
  let busy = $state(false)
  let note = $state<string | null>(null)
  let failure = $state<string | null>(null)
  /// Whether the last copy saved went without the reading history.
  let historyLeftOut = $state(false)
  let progress = $state<{ done: number; total: number } | null>(null)
  let file = $state<HTMLInputElement | null>(null)
  /// Whether a saved file can be reached here at all. A phone cannot: the
  /// webview drops a download without saying so, which had this report a
  /// backup saved when nothing had been written anywhere.
  let handoff = $state<api.HandoffMode | null>(null)

  $effect(() => {
    void api
      .handoffState()
      .then((state) => (handoff = state.handoff))
      .catch(() => (handoff = 'none'))
  })

  async function save() {
    busy = true
    failure = null
    note = null
    historyLeftOut = false
    try {
      const gathered = await gather({
        favorites: api.favorites,
        artists: api.followedArtists,
        history: api.history,
        traces: api.traces,
      })
      const { backup } = gathered
      const name = nameFor()
      const text = JSON.stringify(backup, null, 2)
      const counted = {
        works: backup.favorites.length,
        artists: backup.artists.length,
        read: backup.history.length,
      }
      if (handoff === 'share') {
        // The server writes it and hands it to the operating system, which
        // asks where it should go. Nothing a page can do reaches that.
        await api.handOverFile(name, text)
        note = t('backup.sent', counted)
      } else {
        offer(text, name)
        note = t('backup.saved', counted)
      }
      historyLeftOut = gathered.historyLeftOut
    } catch (cause) {
      failure = cause instanceof Error ? cause.message : String(cause)
    } finally {
      busy = false
    }
  }

  /// A blob the browser saves under a name, which is as close as a page gets
  /// to writing a file.
  ///
  /// The link has to be in the document before it is pressed - a detached one
  /// is ignored by some browsers - and the blob has to outlive the press,
  /// which revoking it in the same tick did not let it do for a large backup.
  function offer(text: string, name: string) {
    const url = URL.createObjectURL(new Blob([text], { type: 'application/json' }))
    const link = document.createElement('a')
    link.href = url
    link.download = name
    link.style.display = 'none'
    document.body.append(link)
    link.click()
    link.remove()
    setTimeout(() => URL.revokeObjectURL(url), 0)
  }

  async function load(event: Event) {
    const chosen = (event.currentTarget as HTMLInputElement).files?.[0]
    if (!chosen) return
    busy = true
    failure = null
    note = null
    historyLeftOut = false
    progress = null
    try {
      checkSize(chosen.size)
      const backup = unpack(await chosen.text())
      const result = await restore(
        backup,
        {
          favorite: api.addFavorite,
          follow: api.followArtist,
          progress: api.recordProgress,
          searches: (searches) => takeIn({ searches }),
        },
        (done, total) => (progress = { done, total }),
      )
      library.loaded = false
      await library.load().catch(() => {})
      note =
        result.failed === 0
          ? t('backup.restored', { n: result.done })
          : t('backup.restoredSome', { n: result.done - result.failed, failed: result.failed })
    } catch (cause) {
      failure =
        cause instanceof NotABackup
          ? t('backup.notOurs')
          : cause instanceof TooBig
            ? t('backup.tooBig')
            : String(cause)
    } finally {
      busy = false
      progress = null
      if (file) file.value = ''
    }
  }
</script>

<section class="backup">
  <p class="what">{t('backup.what')}</p>
  <div class="row">
    {#if handoff !== 'none'}
      <button onclick={save} disabled={busy}>
        {handoff === 'share' ? t('backup.send') : t('backup.save')}
      </button>
    {/if}
    <button onclick={() => file?.click()} disabled={busy}>{t('backup.load')}</button>
    <input
      bind:this={file}
      type="file"
      accept="application/json,.json"
      onchange={load}
      hidden
    />
    {#if progress}
      <span class="muted">{t('backup.putting', { done: progress.done, total: progress.total })}</span>
    {:else if note}
      <span class="muted">{note}</span>
    {/if}
  </div>
  {#if historyLeftOut}<p class="bad">{t('backup.withoutHistory')}</p>{/if}
  {#if failure}<p class="bad">{failure}</p>{/if}
</section>

<style>
  .backup {
    margin-top: 2rem;
    padding-top: 1rem;
    border-block-start: 1px solid var(--line);
  }
  .what {
    margin: 0 0 0.5rem;
    color: var(--muted);
    font-size: var(--text-sm);
    max-width: 68ch;
    text-wrap: pretty;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
  }
  .row button {
    font-size: var(--text-md);
    padding: 0.35rem 0.7rem;
  }
  .muted {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .bad {
    color: var(--danger);
    font-size: var(--text-sm);
    margin: 0.5rem 0 0;
  }
</style>
