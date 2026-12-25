<script lang="ts">
  import { tick } from 'svelte'
  import * as api from '../lib/api'
  import { MESSAGES, contentTag, i18n, kindName, t, type Key, number } from '../lib/i18n.svelte'
  import AppHeader from '../lib/AppHeader.svelte'
  import LocalePicker from '../lib/LocalePicker.svelte'
  import CorpusOffer from '../lib/CorpusOffer.svelte'
  import Card from '../lib/Card.svelte'
  import ErrorNote from '../lib/ErrorNote.svelte'
  import TypedText from '../lib/TypedText.svelte'
  import Backup from '../lib/Backup.svelte'
  import { toDialogue } from '../lib/router'
  import { meaningSearchOffered } from '../lib/meaning'
  import { forget as forgetResults } from '../lib/results.svelte'
  import { splitTags } from '../lib/tags'
  import { noteUpdate } from '../lib/updateNotice.svelte'

  type ImportedLine = { file: string; added: number; skipped: number } | { file: string; error: string }

  const LANGUAGES = ['all', 'korean', 'japanese', 'english']
  const KINDS = ['all', 'doujinshi', 'manga']
  const CAPS = [
    { label: '1 MB/s', value: 1 * 1024 * 1024 },
    { label: '3 MB/s', value: 3 * 1024 * 1024 },
    { label: '6 MB/s', value: 6 * 1024 * 1024 },
  ]

  let status = $state<api.DialogueStatus | null>(null)
  let statusError = $state<unknown>(null)
  // Kept apart from `statusError`, which the next status poll clears: a
  // change that was not saved has to stay said until the next change.
  let indexingSettingError = $state<unknown>(null)

  let importText = $state('')
  let importForce = $state(false)
  let importResult = $state<string | null>(null)
  let hunt = $state({ q: '', language: 'korean', kind: 'doujinshi', limit: 500, force: false })
  let huntResult = $state<string | null>(null)

  let update = $state<api.UpdateState | null>(null)
  let atStartError = $state<unknown>(null)
  let model = $state<api.ModelState | null>(null)
  let modelError = $state<unknown>(null)
  let cache = $state<api.StoredList | null>(null)
  let cacheBusy = $state(false)
  let cacheError = $state<unknown>(null)
  let cacheListError = $state<unknown>(null)
  let cacheLoading = $state(false)
  let cacheHeading = $state<HTMLElement | null>(null)
  // Each read of the list takes a number; only the latest may draw its answer.
  let cacheReads = 0
  // Counts the list reads that failed, so a failure that repeats the same
  // sentence is drawn anew and spoken again.
  let cacheListFailures = $state(0)
  let forgetting = $state(false)
  /// The delete of everything is running; a delete of one work is not.
  let forgettingAll = $state(false)
  let forgetAllButton = $state<HTMLButtonElement | null>(null)
  let forgetCancelButton = $state<HTMLButtonElement | null>(null)
  let pack = $state<api.EmbedderSettings | null>(null)
  let packCheck = $state<api.PackCheck | null>(null)
  let packBusy = $state(false)
  let packError = $state<unknown>(null)


  let artifactDir = $state('')
  /// The folder an import started from, said back as it was typed.
  let artifactStarted = $state<{ chunks: string; directory: string } | null>(null)
  let artifactError = $state<string | null>(null)
  let backgroundOnly = $state(true)
  let shards = $state<api.ShardListing | null>(null)
  // Earlier export files no longer offered because tsuburu can no longer be
  // sure they hold only what the reader shares; the delete still removes
  // them, and the next export too.
  let withdrawnExports = $state(0)
  let removedExports = $state(0)
  // Exported files the delete would still remove, so it is offered even once
  // nothing read is kept, and can be tried again after a removal failed.
  const exportFilesLeft = $derived((shards?.files.length ?? 0) + withdrawnExports)
  const exportsLeft = $derived(exportFilesLeft > 0)
  // Works the reader opened that are kept out of every share but not listed:
  // with read indexing off that is all of them, so they are counted.
  const keptOut = $derived(cache ? cache.unlisted + cache.withheld : 0)
  // Whether "Delete all of it" has anything to take. A withheld work with
  // sweep text is not taken, so it alone offers no delete.
  const forgettable = $derived(!!cache && (cache.total > 0 || cache.unlisted > 0 || exportsLeft))
  // Shard-named files no export recorded, which tsuburu neither offers nor
  // removes unless the reader confirms. `confirmedOld` is the set counted
  // when the question opened, and the only one the answer removes.
  let oldShards = $state<api.OldShard[]>([])
  let removingOld = $state(false)
  let confirmedOld = $state<api.OldShard[]>([])
  let oldBusy = $state(false)
  // What failed, and the sentence for it: counting and removing fail apart.
  let oldError = $state<{ cause: unknown; sentence: Key } | null>(null)
  // How many the last removal took, spoken once the block it sat in is gone.
  let oldOutcome = $state('')
  let removeOldButton = $state<HTMLButtonElement | null>(null)
  let removeOldCancelButton = $state<HTMLButtonElement | null>(null)
  let shareHeading = $state<HTMLElement | null>(null)
  let exchangeResult = $state<string | null>(null)
  /// One line per imported file, its name said back as the file is called.
  let importedLines = $state<ImportedLine[]>([])
  let exchanging = $state(false)
  // What this machine can do with an exported file: shown where it is on a
  // computer, handed to the operating system on a phone. Null until asked -
  // offering the wrong one is how a phone came to list files it could not
  // reach.
  let handoff = $state<api.HandoffMode | null>(null)
  // The names of the hand-over that failed, so only the button that asked
  // for it is described by the failure.
  let handoffFailure = $state<{ cause: unknown; names: string[] } | null>(null)

  /// The server's named cause, when the catalogue has one.
  /// Of the kinds only `storage` says more than a control's own sentence.
  /// `bad_request` and `unsupported` are vaguer, and `network` names hitomi
  /// while `request()` also gives it to a page that never reached tsuburu
  /// and to the reader's own embedding server not answering.
  function namedCause(cause: unknown): string | null {
    if (!(cause instanceof api.ApiError)) return null
    const named = cause.code ? (`error.code.${cause.code}` as Key) : null
    if (named && named in MESSAGES) return t(named)
    if (cause.kind === 'storage') return t('error.storage')
    return null
  }

  /// The reader's own sentence for a failed control: the named cause, else
  /// what the control could not do.
  const explainFailure = (cause: unknown, fallback: Key) => namedCause(cause) ?? t(fallback)

  /// The control's own sentence and then the named cause, where what the
  /// control did not do is the news: a refused delete has to say the lines
  /// are still kept.
  function explainRefusal(cause: unknown, sentence: Key): string {
    const named = namedCause(cause)
    if (!named) return t(sentence)
    // Japanese runs one sentence into the next after 。 with no space.
    return i18n.locale === 'ja' ? `${t(sentence)}${named}` : `${t(sentence)} ${named}`
  }

  const failureDetail = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause))

  // Fetching several gigabytes takes long enough that the switch has to keep
  // saying so. Asked unconditionally: turning it on answers before the first
  // byte moves, so what it says at that moment is no guide to what to do next.
  $effect(() => {
    if (!meaningSearchOffered || stopped) return
    void refreshModel()
    const timer = setInterval(() => void refreshModel(), 1000)
    return () => clearInterval(timer)
  })

  async function refreshModel() {
    try {
      model = await api.modelState()
    } catch {
      // Keeps the last answer and says nothing: nobody pressed anything, and
      // the line under the switch is the switch's own alert.
    }
  }

  async function toggleModel() {
    const on = model?.state === 'ready' || model?.state === 'fetching' || model?.state === 'starting'
    modelError = null
    try {
      model = on ? await api.disableModel() : await api.enableModel()
    } catch (cause) {
      modelError = cause
    }
  }

  /// What the weights weigh, so the switch can say so before it has them.
  const WEIGHTS = 2_496_703_776
  const gigabytes = (n: number) => `${(n / 1073741824).toFixed(1)} GB`
  const megabytes = (n: number) => `${(n / 1048576).toFixed(0)} MB`

  // The program asks once when it starts; this is only so the answer, and the
  // fetching after it, reach the screen.
  $effect(() => {
    if (stopped) return
    void refreshUpdate()
    const timer = setInterval(() => void refreshUpdate(), 1500)
    return () => clearInterval(timer)
  })

  // Only the desktop program offers it; a phone or a server on a network
  // has no window to start it from again. Once it has stopped, the polls
  // above stop too: there is nothing left to ask.
  let quitOffered = $state(false)
  let quitting = $state(false)
  let quitFailed = $state(false)
  let stopped = $state(false)

  $effect(() => {
    void api
      .quitState()
      .then((q) => (quitOffered = q.available))
      // Left unoffered when the question could not be asked.
      .catch(() => {})
  })

  async function quitNow() {
    if (quitting) return
    quitFailed = false
    quitting = true
    try {
      await api.quit()
      stopped = true
    } catch {
      quitFailed = true
    } finally {
      quitting = false
    }
  }

  async function refreshUpdate() {
    try {
      showUpdate(await api.updateState())
    } catch {
      // Nothing to say if the question itself could not be asked.
    }
  }

  /// Every answer about the update also reaches the dot on the Settings tab.
  function showUpdate(next: api.UpdateState) {
    update = next
    noteUpdate(next)
  }

  async function setCheckAtStart(input: HTMLInputElement) {
    atStartError = null
    try {
      showUpdate(await api.setCheckAtStart(input.checked))
    } catch (cause) {
      // Svelte does not write `checked` again when the kept value has not
      // changed, so the box is put back by hand to what is kept.
      input.checked = update?.check_at_start ?? true
      atStartError = cause
    }
  }

  // The status line is what makes a miss readable as "not yet" instead of
  // "does not exist", so keep it fresh while the page is open.
  $effect(() => {
    if (stopped) return
    void refreshStatus()
    const timer = setInterval(() => void refreshStatus(), 5000)
    return () => clearInterval(timer)
  })

  async function refreshStatus() {
    try {
      status = await api.dialogueStatus()
      statusError = null
    } catch (cause) {
      statusError = cause
    }
  }

  $effect(() => {
    if (meaningSearchOffered) void api.getPack().then((p) => (pack = p)).catch(() => {})
    void loadCache()
  })

  // A list that could not be read keeps what it showed: the fault that
  // refused a delete usually refuses the read too, and an empty list would
  // say the read text is gone while all of it is kept.
  // Answers whether this read was the latest, so its answer is on screen.
  async function loadCache(): Promise<boolean> {
    const read = ++cacheReads
    cacheLoading = true
    try {
      const answer = await api.stored(true, 24)
      if (read !== cacheReads) return false
      cache = answer
      cacheListError = null
      return true
    } catch (cause) {
      if (read !== cacheReads) return false
      cacheListError = cause
      cacheListFailures += 1
      return true
    } finally {
      if (read === cacheReads) cacheLoading = false
    }
  }

  // `aria-disabled` rather than `disabled`: disabling the focused button
  // would drop keyboard focus to the page body while the read is in flight.
  // A read that succeeds removes the button, so focus goes to the list's
  // heading instead. For a pointer press (`detail` above 0; a keyboard click
  // has 0) only when the heading is in view and without scrolling: Chromium
  // and the Android WebView focus a tapped button, and the move would scroll
  // the page up past the list the reader was looking at. Not when the reader
  // has moved focus since, nor when a later read took this one's place.
  async function retryCache(event: MouseEvent) {
    if (cacheLoading) return
    const byPointer = event.detail > 0
    const drawn = await loadCache()
    if (!drawn || cacheListError) return
    await tick()
    if (document.activeElement && document.activeElement !== document.body) return
    if (!cacheHeading || (byPointer && !isInView(cacheHeading))) return
    cacheHeading.focus({ preventScroll: byPointer })
  }

  function isInView(element: HTMLElement): boolean {
    const { top, bottom } = element.getBoundingClientRect()
    return top >= 0 && bottom <= window.innerHeight
  }

  // The question takes the place of the button that asked it, so focus
  // would fall to the page; it goes to the safe answer instead. The button
  // is `aria-disabled` rather than `disabled` while a delete runs, so focus
  // sent back to it lands; this guard stops the press.
  async function askForgetAll() {
    if (cacheBusy) return
    forgetting = true
    await tick()
    forgetCancelButton?.focus()
  }

  // Taking the question back while the delete runs would not stop it. A
  // delete of one work from the list below may run meanwhile; it does not
  // hold the question open.
  async function cancelForgetAll() {
    if (forgettingAll) return
    forgetting = false
    await tick()
    forgetAllButton?.focus()
  }

  function onForgetConfirmKey(event: KeyboardEvent) {
    if (event.key !== 'Escape') return
    event.preventDefault()
    void cancelForgetAll()
  }

  // What a delete took leaves the list at once, so a list that then cannot be
  // read again does not keep offering works that are gone.
  function dropFromCache(id: number) {
    if (!cache) return
    const gone = cache.items.find((item) => item.id === id)
    if (!gone) return
    cache = {
      ...cache,
      items: cache.items.filter((item) => item.id !== id),
      total: Math.max(0, cache.total - 1),
      bytes: Math.max(0, cache.bytes - gone.bytes),
    }
  }

  // The list is read again after a refusal too: a refused delete removes
  // nothing, but the list on screen may be out of date by then.
  async function forgetOne(id: number) {
    cacheBusy = true
    cacheError = null
    try {
      await api.forget(id)
      dropFromCache(id)
    } catch (cause) {
      cacheError = cause
    } finally {
      await loadCache()
      // The delete removes the export files that held the work.
      void reloadShards()
      cacheBusy = false
    }
  }

  // `aria-disabled` on its button rather than `disabled`, so keyboard focus
  // stays on it while the delete runs; this guard stops the second press.
  async function forgetEverything() {
    if (cacheBusy) return
    cacheBusy = true
    forgettingAll = true
    cacheError = null
    try {
      await api.forgetRead()
      forgetting = false
      if (cache) cache = { ...cache, items: [], total: 0, bytes: 0, unlisted: 0 }
      // The delete removed every exported shard, so none is offered until the
      // folder has been read again.
      shards = null
    } catch (cause) {
      // The lines went and some files did not: the sentence counts what the
      // list still offers, so it is read first.
      if (filesLeft(cause)) await reloadShards()
      cacheError = cause
    } finally {
      await loadCache()
      void reloadShards()
      void reloadOldShards()
      cacheBusy = false
      forgettingAll = false
      await settleForgetAll()
    }
  }

  const filesLeft = (cause: unknown) => cause instanceof api.ApiError && cause.code === 'exports_left'

  // A delete that forgot the lines but left exported files must not say the
  // lines are still kept.
  function forgetFailure(cause: unknown): string {
    if (!filesLeft(cause)) return explainRefusal(cause, 'settings.failed.forget')
    return exportFilesLeft > 0
      ? t('settings.failed.forgetExportsLeft', { n: number(exportFilesLeft) })
      : t('settings.failed.forgetExportsLeftUncounted')
  }

  // The pressed answer kept focus while it ran, but after a delete that
  // went through the question is gone with it, so focus may have fallen to
  // the page: back to the question if it still stands, else to what is
  // left of the list.
  async function settleForgetAll() {
    await tick()
    if (document.activeElement && document.activeElement !== document.body) return
    ;(forgetCancelButton ?? forgetAllButton ?? cacheHeading)?.focus()
  }

  async function reloadOldShards() {
    try {
      oldShards = (await api.oldShards()).files
    } catch {
      // Nothing is offered for removal that may not be there.
      oldShards = []
    }
  }

  // Counted again as the question opens, so what the reader confirms is
  // exactly what they were told.
  async function askRemoveOld() {
    oldError = null
    oldOutcome = ''
    let counted: api.OldShard[]
    try {
      counted = (await api.oldShards()).files
    } catch (cause) {
      oldError = { cause, sentence: 'settings.failed.oldExportsRead' }
      return
    }
    oldShards = counted
    confirmedOld = counted
    if (counted.length === 0) {
      // The button that asked is gone with the line it sat beside, so focus
      // moves on and the status says why it went.
      oldOutcome = t('dialogue.noOldLeft')
      await tick()
      shareHeading?.focus()
      return
    }
    removingOld = true
    await tick()
    removeOldCancelButton?.focus()
  }

  // Taking the question back while the removal runs would not stop it.
  async function cancelRemoveOld() {
    if (oldBusy) return
    removingOld = false
    await tick()
    removeOldButton?.focus()
  }

  function onRemoveOldKey(event: KeyboardEvent) {
    if (event.key !== 'Escape') return
    event.preventDefault()
    void cancelRemoveOld()
  }

  // `aria-disabled` on its button rather than `disabled`, so keyboard focus
  // stays on it while the removal runs; this guard stops the second press.
  async function removeOld() {
    if (oldBusy) return
    oldBusy = true
    oldError = null
    oldOutcome = ''
    let removed: number | null = null
    try {
      removed = (await api.removeOldShards(confirmedOld)).removed
      removingOld = false
    } catch (cause) {
      oldError = { cause, sentence: 'settings.failed.removeOldExports' }
    } finally {
      await reloadOldShards()
      if (removingOld) narrowConfirmedOld()
      oldBusy = false
      if (removed !== null) oldOutcome = t('dialogue.removedOld', { n: number(removed) })
      await tick()
      // The pressed answer kept focus while it ran. The question stays
      // after a failure; after a success the block may be gone altogether,
      // and the heading above it is what is left.
      if (!document.activeElement || document.activeElement === document.body) {
        ;(removeOldCancelButton ?? removeOldButton ?? shareHeading)?.focus()
      }
    }
  }

  // After a removal that took some of the files, the question asks about
  // those still there and no others.
  function narrowConfirmedOld() {
    const listed = new Set(oldShards.map((file) => file.name))
    confirmedOld = confirmedOld.filter((file) => listed.has(file.name))
    if (confirmedOld.length === 0) removingOld = false
  }

  async function reloadShards() {
    try {
      const listing = await api.storedShards()
      // The list does not say how many works a file holds; the export's own
      // answer did, and a file still listed holds the same.
      const counted = new Map((shards?.files ?? []).map((file) => [file.name, file.galleries]))
      const files = listing.files.map((file) => ({ ...file, galleries: counted.get(file.name) ?? file.galleries }))
      shards = files.length ? { ...listing, files } : null
      countWithdrawn(listing)
    } catch {
      // A folder that cannot be read offers no file, rather than names that
      // may be gone.
      shards = null
      withdrawnExports = 0
    }
  }

  function countWithdrawn(listing: api.ShardListing) {
    withdrawnExports = listing.withdrawn ?? 0
    removedExports = listing.removed ?? 0
  }

  async function savePack() {
    if (!pack) return
    packBusy = true
    packError = null
    packCheck = null
    try {
      pack = await api.setPack(pack)
      packCheck = await api.checkPack()
    } catch (cause) {
      packError = cause
    } finally {
      packBusy = false
    }
  }

  async function toggleIndexing() {
    if (!status?.settings) return
    await updateSetting({ enabled: !status.settings.enabled })
  }

  /// `putBack` writes the kept value into the control that fired after a
  /// refusal: Svelte does not write `checked` or `value` back when the kept
  /// value has not changed, and drawing the control again would move focus.
  async function updateSetting(
    changes: Partial<api.GrinderSettings>,
    putBack: (kept: api.GrinderSettings) => void = () => {},
  ) {
    if (!status?.settings) return
    const kept = status.settings
    try {
      await api.updateGrinder({ ...kept, ...changes })
      indexingSettingError = null
    } catch (cause) {
      indexingSettingError = cause
      putBack(kept)
    }
    await refreshStatus()
  }

  async function toggleKind(kind: string, box: HTMLInputElement) {
    if (!status?.settings) return
    const kinds = status.settings.kinds.includes(kind)
      ? status.settings.kinds.filter((k) => k !== kind)
      : [...status.settings.kinds, kind]
    // The sweep needs a kind, so the last one stays ticked. Svelte does not
    // write `checked` back while the kept list still holds it.
    if (kinds.length === 0) {
      box.checked = true
      return
    }
    await updateSetting({ kinds }, (kept) => (box.checked = kept.kinds.includes(kind)))
  }

  async function submitImport(event: SubmitEvent) {
    event.preventDefault()
    importResult = null
    try {
      const r = await api.enqueueDialogue(importText, importForce)
      importResult = t('dialogue.importQueued', { found: r.found, added: r.added })
      importText = ''
      await refreshStatus()
    } catch (cause) {
      importResult = cause instanceof Error ? cause.message : String(cause)
    }
  }

  async function submitHunt(event: SubmitEvent) {
    event.preventDefault()
    huntResult = null
    try {
      const r = await api.huntDialogue({
        q: hunt.q,
        language: hunt.language,
        kind: hunt.kind,
        limit: hunt.limit,
        force: hunt.force,
      })
      huntResult = t('dialogue.huntQueued', { found: r.found, added: r.added })
      await refreshStatus()
    } catch (cause) {
      huntResult = cause instanceof Error ? cause.message : String(cause)
    }
  }

  async function submitArtifact(event: SubmitEvent) {
    event.preventDefault()
    artifactStarted = null
    artifactError = null
    try {
      const p = await api.importArtifact(artifactDir)
      artifactStarted = { chunks: number(p.chunks_total), directory: p.directory }
      await refreshStatus()
    } catch (cause) {
      artifactError = cause instanceof Error ? cause.message : String(cause)
    }
  }

  // `aria-disabled` on its button rather than `disabled`, so keyboard focus
  // stays on it while the export runs; this guard stops the second press.
  async function exportShards() {
    if (exchanging) return
    exchanging = true
    exchangeResult = null
    importedLines = []
    // A hand-over failure was about the files this export replaces.
    handoffFailure = null
    try {
      shards = await api.exportShards(backgroundOnly)
      // An export replaces every earlier file, withdrawn ones included.
      withdrawnExports = 0
      removedExports = 0
      // The directory is only worth naming where the reader can open it. On
      // a phone it is inside the app, reachable by nothing on the device.
      exchangeResult =
        handoff === 'share'
          ? t('dialogue.exportedHere', { files: shards.files.length })
          : t('dialogue.exported', {
              files: shards.files.length,
              directory: shards.directory,
            })
    } catch (cause) {
      exchangeResult =
        cause instanceof api.ApiError && cause.code === 'history_unread'
          ? t('error.code.history_unread')
          : cause instanceof Error
            ? cause.message
            : String(cause)
      // The new files may be written while an earlier one could not be
      // removed, and the list has to say so. Not after a success: its answer
      // is the only one that says how many works each file holds.
      void reloadShards()
    } finally {
      exchanging = false
      void reloadOldShards()
    }
  }

  async function handOver(names: string[]) {
    handoffFailure = null
    try {
      await api.handOverShards(names)
    } catch (cause) {
      handoffFailure = { cause, names }
      // A file may have been withdrawn and removed since the list was drawn.
      void reloadShards()
    }
  }

  const describesHandoff = (names: string[]) =>
    handoffFailure && handoffFailure.names.join('/') === names.join('/') ? 'handoff-failure' : undefined

  // Both asked once: what this machine does with a file, and which files are
  // already written. Without the second, restarting tsuburu left shards on
  // the disk that the interface no longer mentioned.
  $effect(() => {
    void api
      .handoffState()
      .then((state) => (handoff = state.handoff))
      .catch(() => (handoff = 'none'))
    void api
      .storedShards()
      .then((listing) => {
        if (!shards && listing.files.length) shards = listing
        countWithdrawn(listing)
      })
      .catch(() => {})
    void reloadOldShards()
  })

  async function importFiles(event: Event) {
    const input = event.currentTarget as HTMLInputElement
    const files = Array.from(input.files ?? [])
    if (files.length === 0) return
    exchanging = true
    exchangeResult = null
    importedLines = []
    const lines: ImportedLine[] = []
    for (const file of files) {
      try {
        const r = await api.importShard(file)
        lines.push({ file: file.name, added: r.added, skipped: r.skipped })
      } catch (cause) {
        lines.push({ file: file.name, error: cause instanceof Error ? cause.message : String(cause) })
      }
    }
    importedLines = lines
    exchanging = false
    input.value = ''
    await refreshStatus()
  }

  let hidden = $state<string[]>([])
  let hiddenDraft = $state('')
  let hiddenBusy = $state(false)

  $effect(() => {
    void api.hiddenTags().then((h) => (hidden = h.tags)).catch(() => {})
  })

  async function saveHidden(next: string[]) {
    hiddenBusy = true
    try {
      hidden = (await api.setHiddenTags(next)).tags
    } catch {
      // A library that cannot be written to is already reported elsewhere.
    } finally {
      hiddenBusy = false
    }
  }

  async function addHidden(event: SubmitEvent) {
    event.preventDefault()
    const added = splitTags(hiddenDraft).filter((tag) => !hidden.includes(tag))
    hiddenDraft = ''
    if (!added.length) return
    await saveHidden([...hidden, ...added])
  }

  let home = $state<string[]>([])
  let homeDraft = $state('')
  let homeBusy = $state(false)

  $effect(() => {
    void api.homeTags().then((h) => (home = h.tags)).catch(() => {})
  })

  async function saveHome(next: string[]) {
    homeBusy = true
    try {
      home = (await api.setHomeTags(next)).tags
      // A first screen remembered from before would be put back as it was.
      forgetResults()
    } catch {
      // A library that cannot be written to is already reported elsewhere.
    } finally {
      homeBusy = false
    }
  }

  async function addHome(event: SubmitEvent) {
    event.preventDefault()
    const added = splitTags(homeDraft).filter((tag) => !home.includes(tag))
    homeDraft = ''
    if (!added.length) return
    await saveHome([...home, ...added])
  }

  let kept = $state<api.KeptCards | null>(null)
  let forgettingKept = $state(false)

  $effect(() => {
    void api.keptCards().then((k) => (kept = k)).catch(() => {})
  })

  async function forgetKept() {
    forgettingKept = true
    try {
      kept = await api.forgetKeptCards()
    } catch {
      // A library that cannot be written to is already reported elsewhere.
    } finally {
      forgettingKept = false
    }
  }

  const formatBytes = (n: number) =>
    n >= 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`

  const percent = (n: number, d: number) => (d > 0 ? Math.round((n / d) * 100) : 0)
  const coverage = $derived(status?.coverage ?? null)
  const settings = $derived(status?.settings ?? null)
  const running = $derived(status?.status ?? null)
</script>

<!-- One line per failed control. The sentence is the reader's language and
     is what the control points at; the server's English stays behind
     Details for a bug report. -->
<!-- A new `drawn` draws the sentence anew, so a failure that repeats is
     spoken again, while Details stays open if the reader opened it. -->
{#snippet failure(id: string, cause: unknown, said: string, drawn = 0)}
  <div class="failure">
    {#key drawn}
      <p class="muted small" role="alert" {id}>{said}</p>
    {/key}
    <details class="muted small">
      <summary>{t('error.details')}</summary>
      <p lang="en">{failureDetail(cause)}</p>
    </details>
  </div>
{/snippet}

<AppHeader active="settings" />

{#if stopped}
  <main>
    <h1>{t('quit.stopped')}</h1>
    <p class="muted">{t('quit.stoppedNote')}</p>
  </main>
{:else}
<main>
  <h1>{t('nav.settings')}</h1>

  <!-- Its home. It used to live only in the bar at the top of every screen,
       which on a phone is a row of chrome spent on something nobody changes
       twice. -->
  <section class="panel">
    <label class="row tongue">
      <h2>{t('nav.locale')}</h2>
      <LocalePicker />
    </label>
  </section>

  <section class="panel version" class:offer={update?.state === 'found' || update?.state === 'blocked'}>
      <div class="row">
        <div>
          <h2>{t('update.title')}</h2>
          <p class="muted small">
            {#if update?.state === 'found'}
              {t('update.found', { version: update.version ?? '' })}
              {#if update.notes}&middot; {update.notes}{/if}
            {:else if update?.state === 'fetching'}
              {t('update.fetching', {
                done: megabytes(update.done ?? 0),
                total: megabytes(update.total ?? 0),
              })}
            {:else if update?.state === 'ready'}
              {update.platform === 'android'
                ? t('update.readyPhone', { version: update.version ?? '' })
                : t('update.ready', { version: update.version ?? '' })}
            {:else if update?.state === 'blocked'}
              {t('update.blocked', { version: update.version ?? '' })}
            {:else if update?.state === 'failed'}
              {t('update.failed', { error: update.error ?? '' })}
            {:else if update && !update.published}
              {t('update.unpublished')}
            {:else if update?.state === 'check_failed'}
              {update.reason === 'network' ? t('update.checkOffline') : t('update.checkFailed')}
            {:else if update?.state === 'checking' || !update}
              {t('update.checking')}
            {:else if update.state === 'idle'}
              {t('update.unasked')}
            {:else if update.state === 'current'}
              {t('update.none')}
            {/if}
          </p>
        </div>

        {#if update?.state === 'found' && update.platform !== 'ios'}
          <button class="primary" onclick={() => void api.applyUpdate().then(showUpdate)}>
            {t('update.get', { version: update.version ?? '' })}
          </button>
        {:else if update?.state === 'blocked'}
          <!-- Android gives this permission no dialogue to ask in, so the
               only thing the app can do is open the screen that has it. The
               panel goes back to offering the update by itself once it is
               granted. -->
          <button
            class="primary"
            onclick={() => void api.allowInstalling().then(showUpdate)}
          >
            {t('update.allow')}
          </button>
        {:else if update?.published && !['found', 'fetching', 'ready'].includes(update.state)}
          <button onclick={() => void api.checkUpdate().then(showUpdate)}>
            {t('update.check')}
          </button>
        {/if}
      </div>
      <!-- Nothing on an iPhone may install anything, this app included.
           Saying what to do is all there is to offer. A line of its own:
           beside the version text in the row that does not wrap, it took
           the room the title needs. -->
      {#if update?.state === 'found' && update.platform === 'ios'}
        <p class="muted small">{t('update.resign')}</p>
      {/if}
      <!-- Only once it is known. Before the first answer arrives this said
           "Running" and then nothing, which on a phone is long enough to
           read. -->
      {#if update?.here}
        <p class="muted small">{t('update.here', { version: update.here })}</p>
      {/if}
      <!-- A copy built from source never asks, so it has nothing to turn off. -->
      {#if update?.published}
        <label class="check">
          <input
            type="checkbox"
            checked={update.check_at_start}
            aria-describedby={atStartError ? 'at-start-failure' : undefined}
            onchange={(e) => void setCheckAtStart(e.currentTarget)}
          />
          {t('update.atStart')}
        </label>
        {#if atStartError}{@render failure('at-start-failure', atStartError, explainFailure(atStartError, 'settings.failed.atStart'))}{/if}
      {/if}
    </section>

  {#if quitOffered}
    <section class="panel quit">
      <div class="row">
        <div>
          <h2>{t('quit.title')}</h2>
          <p class="muted small">{t('quit.note')}</p>
        </div>
        <button disabled={quitting} onclick={() => void quitNow()}>{t('quit.button')}</button>
      </div>
      {#if quitFailed}
        <p class="muted small" role="alert">{t('quit.failed')}</p>
      {/if}
    </section>
  {/if}

  <!-- Reading dialogue out of pictures is not something every platform can
       do, and the notice stands in for the panels that need it - not for an
       update or a backup, which are no business of the dialogue's, and hiding
       them left a phone with a settings screen one sentence long.
       The index itself is text. What is in it is searchable, the published
       corpus can still be fetched, and its size can still be seen and
       dropped - so the offer stands beside the notice rather than behind
       it, and so do the two panels further down. -->
  {#if status && !status.recognition}
    <div class="panel">
      <strong>{status.supported ? t('dialogue.noRecognition') : t('dialogue.unsupported')}</strong>
      <p class="muted">
        {status.note
          ? t('dialogue.unsupportedNote', { note: status.note })
          : t('dialogue.unsupportedPlain')}
      </p>
      {#if status.counts}
        <p class="muted small">{t('dialogue.indexed', { n: number(status.counts.done) })}</p>
      {/if}
    </div>
    {#if status.supported}
      <CorpusOffer standing />
    {/if}
  {/if}

  <!-- Its own gate rather than the sweep's. Meaning search is a way of
       reading the index, not a way of adding to it, so what decides it is
       whether anybody builds a model server for this machine - nobody does
       for a phone. Hiding it with the sweep gave the right answer for the
       wrong reason, and would go on hiding it if a phone build appeared. -->
  {#if meaningSearchOffered && (!model || model.supported)}
    <section class="panel switch">
        <div class="row">
          <div>
            <h2>{t('model.title')}</h2>
            <p class="muted small">{t('model.note', { size: gigabytes(WEIGHTS) })}</p>
          </div>
          <button
            class:on={model?.state === 'ready'}
            disabled={!model}
            onclick={toggleModel}
            aria-pressed={model?.state === 'ready'}
            aria-describedby={modelError ? 'model-failure' : undefined}
          >
            {model?.state === 'off' || model?.state === 'failed'
              ? model?.kept
                ? t('model.turnOn')
                : t('model.getIt', { size: gigabytes(WEIGHTS) })
              : t('model.turnOff')}
          </button>
        </div>

        {#if model?.state === 'fetching'}
          <div class="meter" style:--done={`${model.total ? ((model.done ?? 0) / model.total) * 100 : 0}%`}>
            <span>
              {model.what === 'model' ? t('model.gettingWeights') : t('model.gettingServer')}
              &middot; {gigabytes(model.done ?? 0)} / {gigabytes(model.total ?? 0)}
            </span>
          </div>
        {:else if model?.state === 'starting'}
          <p class="muted small">{t('model.starting')}</p>
        {:else if model?.state === 'ready'}
          <p class="muted small">{t('model.ready')}</p>
        {:else if model?.state === 'failed'}
          <p class="muted small">{t('model.failed', { error: model.error ?? '' })}</p>
        {:else if model?.kept}
          <p class="muted small">{t('model.kept', { size: gigabytes(model.bytes) })}</p>
        {/if}
        {#if modelError}{@render failure('model-failure', modelError, explainFailure(modelError, 'settings.failed.model'))}{/if}
    </section>
  {/if}

  <!-- The sweep, and the three things that feed it. Drawn while the status is
       still on its way, because these panels fill themselves in and a screen
       that fills in beats one that jumps into place. -->
  {#if !status || status.recognition}
    <!-- The text somebody else's machine already spent weeks recognising.
         The same offer the search screen makes, said by the same component:
         two of them drifted apart on what the buttons were. -->
    <CorpusOffer standing />

    <section class="panel status">
      <div class="row">
        <div>
          <h2>{t('dialogue.index')}</h2>
          {#if coverage}
            <span class="muted">
              {t('dialogue.coverageTop1k', { percent: percent(coverage.top_1k, 1000) })} ·
              {t('dialogue.coverageTop10k', {
                percent: percent(coverage.top_10k, coverage.top_10k_total),
              })} ·
              {t('dialogue.coverageAll', {
                done: number(coverage.done),
                total: number(coverage.total),
              })}
            </span>
          {:else if status?.counts}
            <span class="muted">
              {t('dialogue.indexed', { n: number(status.counts.done) })}
            </span>
          {:else}
            <span class="muted">{t('dialogue.loadingIndex')}</span>
          {/if}
        </div>
        {#if settings}
          <button class:on={settings.enabled} aria-pressed={settings.enabled} onclick={toggleIndexing}>
            {settings.enabled ? t('dialogue.stop') : t('dialogue.start')}
          </button>
        {/if}
      </div>
      {#if running}
        <p class="muted small">
          {#if running.needs_restart}
            {t('dialogue.restartToIndex')}
          {:else if running.running && running.current}
            {t('dialogue.indexingNow', { id: running.current })}{#if running.current_title}{' — '}<span class="content-lang" lang={contentTag(running.current_title)}>{running.current_title}</span>{/if}
            · {t('dialogue.rate', { rate: running.pages_per_second.toFixed(1) })}
            · {t('dialogue.thisSession', { n: running.galleries_this_session })}
          {:else if settings?.enabled}
            {t('dialogue.waiting')}
          {:else}
            {t('dialogue.off')}
          {/if}
          {#if status?.counts}
            · {t('dialogue.queued', {
              queue: number(status.counts.pending),
              failed: status.counts.failed,
            })}
          {/if}
        </p>
        {#if running.last_error}
          <p class="muted small">{t('dialogue.lastProblem', { error: running.last_error })}</p>
        {/if}
      {/if}
      {#if settings}
        <div class="row small muted">
          <span>
            {t('dialogue.types')}
            {#each KINDS.filter((k) => k !== 'all') as kind (kind)}
              <label class="check">
                <input
                  type="checkbox"
                  checked={settings.kinds.includes(kind)}
                  onchange={(e) => toggleKind(kind, e.currentTarget)}
                />
                {kindName(kind)}
              </label>
            {/each}
          </span>
          <label class="check">
            <input
              type="checkbox"
              checked={settings.read_indexing}
              onchange={(e) => {
                const box = e.currentTarget
                void updateSetting(
                  { read_indexing: box.checked },
                  (kept) => (box.checked = kept.read_indexing),
                )
              }}
            />
            {t('dialogue.readIndexing')}
          </label>
          <label class="check">
            <input
              type="checkbox"
              checked={settings.reindex_imported}
              onchange={(e) => {
                const box = e.currentTarget
                void updateSetting(
                  { reindex_imported: box.checked },
                  (kept) => (box.checked = kept.reindex_imported),
                )
              }}
            />
            {t('dialogue.reindexImported')}
          </label>
          <label>
            {t('dialogue.downloadCap')}
            <select
              value={settings.bytes_per_second}
              onchange={(e) => {
                const select = e.currentTarget
                void updateSetting(
                  { bytes_per_second: Number(select.value) },
                  (kept) => (select.value = String(kept.bytes_per_second)),
                )
              }}
            >
              {#each CAPS as cap (cap.value)}
                <option value={cap.value}>{cap.label}</option>
              {/each}
            </select>
          </label>
        </div>
      {/if}
      {#if indexingSettingError}
        {@render failure(
          'indexing-setting-failure',
          indexingSettingError,
          explainFailure(indexingSettingError, 'settings.failed.atStart'),
        )}
      {/if}
      {#if statusError}
        <ErrorNote error={statusError} onretry={refreshStatus} />
      {/if}
    </section>

    <section class="panel">
      <form onsubmit={submitImport}>
        <h2>{t('dialogue.importHistory')}</h2>
        <p class="muted small">{t('dialogue.importHistoryNote')}</p>
        <textarea
          bind:value={importText}
          rows="3"
          aria-label={t('dialogue.importHistory')}
          placeholder="https://hitomi.la/doujinshi/…-777000777.html"
        ></textarea>
        <div class="row">
          <label class="check">
            <input type="checkbox" bind:checked={importForce} />
            {t('dialogue.readAgain')}
          </label>
          <button type="submit" disabled={!importText.trim()}>{t('dialogue.queue')}</button>
        </div>
        {#if importResult}<p class="muted small">{importResult}</p>{/if}
      </form>
    </section>

    <section class="panel">
      <form onsubmit={submitHunt}>
        <h2>{t('dialogue.hunt')}</h2>
        <p class="muted small">{t('dialogue.huntNote')}</p>
        <div class="row">
          <input
            bind:value={hunt.q}
            placeholder={t('dialogue.huntPlaceholder')}
            aria-label={t('dialogue.huntTerms')}
          />
          <select bind:value={hunt.language} aria-label={t('search.language')}>
            {#each LANGUAGES as l (l)}<option value={l}>{t(`lang.${l}` as Key)}</option>{/each}
          </select>
          <select bind:value={hunt.kind} aria-label={t('search.type')}>
            {#each KINDS as k (k)}<option value={k}>{kindName(k)}</option>{/each}
          </select>
          <input
            type="number"
            bind:value={hunt.limit}
            min="1"
            max="5000"
            aria-label={t('dialogue.limit')}
          />
          <label class="check">
            <input type="checkbox" bind:checked={hunt.force} />
            {t('dialogue.reread')}
          </label>
          <button type="submit">{t('dialogue.queue')}</button>
        </div>
        {#if huntResult}<p class="muted small">{huntResult}</p>{/if}
      </form>
    </section>
  {/if}

  <!-- What is kept and how it is passed around. Both are the index rather
       than the sweep, and a phone holding half a gigabyte of corpus is the
       reader most in need of seeing its size and being able to drop it. -->
  {#if !status || status.supported}
    <section class="panel">
      <div class="exchange">
        <h2 bind:this={cacheHeading} tabindex="-1">{t('dialogue.cache')}</h2>
        <p class="muted small">{t('dialogue.cacheNote')}</p>
        {#if cache && (forgettable || keptOut > 0)}
          {#if cache.total === 0 && keptOut === 0}<p class="muted small">{t('dialogue.cacheEmpty')}</p>{/if}
          {#if keptOut > 0}
            <p class="muted small">{t('dialogue.keptOut', { n: number(keptOut) })}</p>
          {/if}
          {#if forgettable}
            <div class="row">
              {#if cache.total > 0}
                <span class="muted small">
                  {t('dialogue.cacheSummary', {
                    works: number(cache.total),
                    size: formatBytes(cache.bytes),
                  })}{meaningSearchOffered && cache.vectors > 0
                    ? ` · ${t('dialogue.cacheVectors', { n: number(cache.vectors) })}`
                    : ''}
                </span>
              {/if}
              {#if forgetting}
                <!-- A group named by the question, so the answer that takes
                     focus is announced with what it answers. -->
                <span class="forget-confirm" role="group" aria-labelledby="forget-all-question">
                  <span class="muted small" id="forget-all-question">
                    {cache.total > 0
                      ? t('dialogue.forgetConfirm', {
                          works: number(cache.total),
                          size: formatBytes(cache.bytes),
                        })
                      : cache.unlisted > 0
                        ? t('dialogue.forgetKeptOutConfirm')
                        : t('dialogue.forgetExportsConfirm')}
                  </span>
                  <span class="choices">
                    <button
                      onclick={forgetEverything}
                      onkeydown={onForgetConfirmKey}
                      aria-disabled={cacheBusy || undefined}
                    >
                      {t('dialogue.forgetYes')}
                    </button>
                    <button
                      bind:this={forgetCancelButton}
                      onclick={cancelForgetAll}
                      onkeydown={onForgetConfirmKey}
                      aria-disabled={forgettingAll || undefined}
                    >
                      {t('common.cancel')}
                    </button>
                  </span>
                </span>
              {:else}
                <button
                  class="forget-all"
                  bind:this={forgetAllButton}
                  onclick={askForgetAll}
                  aria-disabled={cacheBusy || undefined}
                >
                  {t('dialogue.forgetAll')}
                </button>
              {/if}
            </div>
            <p class="muted small">
              {t(handoff === 'share' ? 'dialogue.forgetTakesExportsHere' : 'dialogue.forgetTakesExports')}
            </p>
          {/if}
          <ul class="kept">
            {#each cache.items as item (item.id)}
              <li>
                <div class="thumb"><Card id={item.id} level={3} /></div>
                <span class="muted small">
                  {t('common.pages', { n: item.pages })} &middot; {formatBytes(item.bytes)}
                </span>
                <button onclick={() => forgetOne(item.id)} disabled={cacheBusy}>
                  {t('dialogue.forget')}
                </button>
              </li>
            {/each}
          </ul>
        {:else if cache && !cacheListError}
          <p class="muted small">{t('dialogue.cacheEmpty')}</p>
        {:else if !cache && !cacheListError}
          <p class="muted small" role="status">{t('dialogue.cacheLoading')}</p>
        {/if}
        {#if cacheError}
          {@render failure('cache-failure', cacheError, forgetFailure(cacheError))}
        {/if}
        {#if cacheListError}
          {@render failure(
            'cache-list-failure',
            cacheListError,
            explainRefusal(cacheListError, 'settings.failed.cacheList'),
            cacheListFailures,
          )}
          <button
            class="retry"
            onclick={retryCache}
            aria-disabled={cacheLoading || undefined}
            aria-describedby="cache-list-failure"
          >
            {t('common.retry')}
          </button>
          <!-- In the page before the read starts, so the busy line is spoken;
               on screen the dimmed retry says it. -->
          <p class="sr-only" role="status">{cacheLoading ? t('dialogue.cacheLoading') : ''}</p>
        {/if}
      </div>

    </section>

    <section class="panel">
      <div class="exchange">
        <h2 bind:this={shareHeading} tabindex="-1">{t('dialogue.share')}</h2>
        <p class="muted small">{t('dialogue.shareNote')}</p>
        <div class="row">
          <label class="check">
            <input type="checkbox" bind:checked={backgroundOnly} />
            {t('dialogue.exportSwept')}
          </label>
          <button class="export" onclick={exportShards} aria-disabled={exchanging || undefined}>
            {t('dialogue.export')}
          </button>
          <label class="upload">
            <input type="file" accept=".tsd" multiple onchange={importFiles} disabled={exchanging} />
            {t('dialogue.importShards')}
          </label>
        </div>
        <p class="muted small">
          {t(handoff === 'share' ? 'dialogue.exportReplacesHere' : 'dialogue.exportReplaces')}
        </p>
        {#if removedExports > 0}
          <p class="muted small">{t('dialogue.removedExports', { n: number(removedExports) })}</p>
        {/if}
        {#if withdrawnExports > 0}
          <p class="muted small">{t('dialogue.withdrawnExports', { n: number(withdrawnExports) })}</p>
        {/if}
        {#if oldShards.length > 0 || removingOld}
          <p class="muted small">
            {t(handoff === 'share' ? 'dialogue.oldExportsHere' : 'dialogue.oldExports', {
              n: number(removingOld ? confirmedOld.length : oldShards.length),
            })}
          </p>
          <div class="row">
            {#if removingOld}
              <!-- A group named by the question, so the answer that takes
                   focus is announced with what it answers. -->
              <span class="forget-confirm" role="group" aria-labelledby="remove-old-question">
                <span class="muted small" id="remove-old-question">
                  {t('dialogue.removeOldConfirm', { n: number(confirmedOld.length) })}
                </span>
                <span class="choices">
                  <button onclick={removeOld} onkeydown={onRemoveOldKey} aria-disabled={oldBusy || undefined}>
                    {t('dialogue.removeOldYes')}
                  </button>
                  <button
                    bind:this={removeOldCancelButton}
                    onclick={cancelRemoveOld}
                    onkeydown={onRemoveOldKey}
                    aria-disabled={oldBusy || undefined}
                  >
                    {t('common.cancel')}
                  </button>
                </span>
              </span>
            {:else}
              <button bind:this={removeOldButton} onclick={askRemoveOld} disabled={oldBusy}>
                {t('dialogue.removeOldExports', { n: number(oldShards.length) })}
              </button>
            {/if}
          </div>
        {/if}
        {#if oldError}
          {@render failure(
            'remove-old-failure',
            oldError.cause,
            explainRefusal(oldError.cause, oldError.sentence),
          )}
        {/if}
        <!-- In the page before a removal ends, so its outcome is spoken. -->
        <p class="sr-only" role="status">{oldOutcome}</p>
        <!-- Always in the page, so a refusal or result put in it is spoken;
             visually hidden while empty, so it adds no gap to the grid. -->
        <p class="muted small" class:sr-only={!exchangeResult && !importedLines.length} role="status">
          {#each importedLines as line, at (at)}{at ? ' · ' : ''}{#if 'error' in line}<span
                class="content-lang"
                lang={contentTag(line.file)}>{line.file}</span
              >: {line.error}{:else}<TypedText
                key="dialogue.shardImported"
                name="file"
                text={line.file}
                values={{ added: line.added, skipped: line.skipped }}
              />{/if}{/each}{exchangeResult ?? ''}
        </p>
        {#if shards && shards.files.length}
          {@const names = shards.files.map((f) => f.name)}
          <ul class="files">
            {#each shards.files as file (file.name)}
              <li>
                <!-- A link that saves the file is right in a browser, here or
                     on another machine, and does nothing at all in the webview
                     a phone shows. So the name is only a link where pressing
                     it would do something. -->
                {#if handoff === 'share'}
                  <span>{file.name}</span>
                {:else}
                  <!-- The download is refused for a file withdrawn since the
                       list was drawn, which the page cannot see; the list
                       read again says so. -->
                  <a href={api.shardUrl(file.name)} download={file.name} onclick={() => void reloadShards()}>{file.name}</a>
                {/if}
                <span class="muted small">
                  {formatBytes(file.bytes)}{file.galleries
                    ? ` · ${t('common.galleries', { n: file.galleries })}`
                    : ''}
                </span>
                {#if handoff === 'share' || handoff === 'reveal'}
                  <button
                    onclick={() => void handOver([file.name])}
                    aria-describedby={describesHandoff([file.name])}
                  >
                    {handoff === 'share' ? t('handoff.share') : t('handoff.reveal')}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
          {#if (handoff === 'share' || handoff === 'reveal') && names.length > 1}
            <button
              onclick={() => void handOver(names)}
              aria-describedby={describesHandoff(names)}
            >
              {handoff === 'share'
                ? t('handoff.shareAll', { n: names.length })
                : t('handoff.revealAll', { n: names.length })}
            </button>
          {/if}
          {#if handoffFailure}{@render failure(
            'handoff-failure',
            handoffFailure.cause,
            explainFailure(handoffFailure.cause, 'settings.failed.handoff'),
          )}{/if}
        {/if}
      </div>
    </section>
  {/if}

  {#if !status || status.recognition}
    <details class="advanced">
      <summary>{t('settings.advanced')}</summary>
      {#if meaningSearchOffered}
        <p class="muted small">{t('settings.advancedNote')}</p>
      {/if}
      <form onsubmit={submitArtifact}>
        <h2>{t('dialogue.artifact')}</h2>
        <p class="muted small">{t('dialogue.artifactNote')}</p>
        <div class="row">
          <input
            bind:value={artifactDir}
            placeholder="/path/to/llm-search-index"
            aria-label={t('dialogue.directory')}
          />
          <button type="submit" disabled={!artifactDir.trim() || status?.import?.running}>
            {t('dialogue.import')}
          </button>
        </div>
        {#if status?.import}
          <p class="muted small">
            {#if status.import.running}
              {t('dialogue.importing', { n: number(status.import.works_seen) })}
            {:else if status.import.error}
              {t('dialogue.importFailed', { error: status.import.error })}
            {:else}
              {t('dialogue.imported', {
                added: number(status.import.added),
                skipped: number(status.import.skipped),
              })}
            {/if}
          </p>
        {:else if artifactStarted}
          <p class="muted small">
            <TypedText
              key="dialogue.artifactStarted"
              name="directory"
              text={artifactStarted.directory}
              values={{ chunks: artifactStarted.chunks }}
            />
          </p>
        {:else if artifactError}
          <p class="muted small">{artifactError}</p>
        {/if}
      </form>
      {#if meaningSearchOffered}
        <form onsubmit={(e) => { e.preventDefault(); void savePack() }}>
          <h2>{t('dialogue.pack')}</h2>
          <p class="muted small">{t('dialogue.packNote')}</p>
          {#if pack}
            <div class="row">
              <input bind:value={pack.url} aria-label={t('dialogue.packUrl')} />
              <input bind:value={pack.model} aria-label={t('dialogue.packModel')} />
              <button
                type="submit"
                disabled={packBusy}
                aria-describedby={packError ? 'pack-failure' : undefined}
              >
                {t('dialogue.packSave')}
              </button>
            </div>
          {/if}
          {#if packBusy}
            <p class="muted small">{t('dialogue.packAsking')}</p>
          {:else if packCheck}
            <p class="muted small">
              {packCheck.ok ? '✓' : '✗'}
              {t('dialogue.packResult', {
                cosine: packCheck.cosine.toFixed(3),
                gallery: packCheck.sample_gallery,
                page: packCheck.sample_page + 1,
                note: packCheck.note,
              })}
            </p>
          {:else if packError}
            {@render failure('pack-failure', packError, explainFailure(packError, 'settings.failed.pack'))}
          {/if}
        </form>
      {/if}
    </details>
  {/if}

  <!-- None of the three below is the dialogue's, so none sits behind its
       notice: what the first screen is for, what a reader never wants to
       see, and what makes the program open quickly on a platform that cannot
       read dialogue at all. -->
  <section class="panel">
    <h2>{t('home.title')}</h2>
    <p class="muted small">{t('home.note')}</p>
    <form class="row" onsubmit={addHome}>
      <input bind:value={homeDraft} placeholder="female:glasses or tag:full_color" aria-label={t('home.add')} />
      <button type="submit" disabled={homeBusy || !homeDraft.trim()}>
        {t('home.addButton')}
      </button>
    </form>
    {#if home.length}
      <ul class="chips">
        {#each home as tag (tag)}
          <li>
            <span class="content-lang" lang={contentTag(tag)}>{tag}</span>
            <button
              class="drop"
              disabled={homeBusy}
              onclick={() => saveHome(home.filter((t) => t !== tag))}
              aria-label={t('home.remove', { tag })}
              title={t('home.remove', { tag })}
            >&times;</button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="muted small">{t('home.empty')}</p>
    {/if}
  </section>

  <section class="panel">
    <h2>{t('hidden.title')}</h2>
    <p class="muted small">{t('hidden.note')}</p>
    <form class="row" onsubmit={addHidden}>
      <input bind:value={hiddenDraft} placeholder="yaoi or guro" aria-label={t('hidden.add')} />
      <button type="submit" disabled={hiddenBusy || !hiddenDraft.trim()}>
        {t('hidden.addButton')}
      </button>
    </form>
    {#if hidden.length}
      <ul class="chips">
        {#each hidden as tag (tag)}
          <li>
            <span class="content-lang" lang={contentTag(tag)}>{tag}</span>
            <button
              class="drop"
              disabled={hiddenBusy}
              onclick={() => saveHidden(hidden.filter((t) => t !== tag))}
              aria-label={t('hidden.remove', { tag })}
              title={t('hidden.remove', { tag })}
            >&times;</button>
          </li>
        {/each}
      </ul>
      <p class="muted small">{t('hidden.slower')}</p>
    {:else}
      <p class="muted small">{t('hidden.empty')}</p>
    {/if}
  </section>

  <section class="panel">
    <div class="row">
      <div>
        <h2>{t('kept.title')}</h2>
        <p class="muted small">{t('kept.note')}</p>
      </div>
      {#if kept && kept.cards > 0}
        <button onclick={forgetKept} disabled={forgettingKept}>{t('kept.forget')}</button>
      {/if}
    </div>
    <p class="muted small">
      {kept && kept.cards > 0 ? t('kept.count', { n: number(kept.cards) }) : t('kept.empty')}
    </p>
  </section>

  <Backup />
</main>
{/if}

<style>
  .tongue {
    align-items: center;
    justify-content: space-between;
    gap: 1rem;
    cursor: pointer;
  }
  .tongue h2 {
    margin: 0;
  }

  .chips {
    list-style: none;
    padding: 0;
    margin: 0.7rem 0 0.4rem;
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
  }
  /* A typed Hangul tag keeps whole words; without `min-width: 0` here and on
     its text, one long unspaced tag is as wide as the whole run and pushes
     the chip past the panel. */
  .chips li {
    display: flex;
    align-items: center;
    gap: 0.15rem;
    min-width: 0;
    padding: 0.15rem 0.2rem 0.15rem 0.5rem;
    border-radius: var(--radius-sm);
    background: var(--surface);
    font-size: var(--text-md);
  }
  .chips li > span {
    min-width: 0;
  }
  /* The text gives up the room; the remove button stays a whole target. */
  .chips .drop {
    flex: none;
    display: grid;
    place-items: center;
    inline-size: 1.6rem;
    block-size: 1.6rem;
    padding: 0;
    background: transparent;
    border-color: transparent;
    color: var(--muted);
    line-height: 1;
  }
  .chips .drop:hover {
    color: var(--danger);
    border-color: transparent;
  }

  /* Dimmed like the app's `button:disabled`, but through the label, the
     border and the fill rather than `opacity`, so the focus ring the busy
     retry or Cancel holds keeps its full contrast. It takes no hover or
     press look, from a pointer or from Space held down; the keyboard path is
     stopped in `retryCache()`, `askForgetAll()`, `forgetEverything()`,
     `cancelForgetAll()`, `removeOld()`, `cancelRemoveOld()` and
     `exportShards()`. */
  .forget-all[aria-disabled='true'],
  .forget-confirm [aria-disabled='true'],
  .retry[aria-disabled='true'],
  .export[aria-disabled='true'] {
    /* The text role at half, for WebKit before iOS 16.2, which drops the
       mix below; every button here takes the text colour. */
    color: rgb(var(--text-rgb) / 50%);
    color: color-mix(in srgb, currentColor 50%, transparent);
    border-color: rgb(var(--edge-rgb) / 50%);
    background-color: rgb(var(--surface-rgb) / 50%);
    pointer-events: none;
    scale: none;
  }
  /* Forced colours replace the mixed colours above with system ones. */
  @media (forced-colors: active) {
    .forget-all[aria-disabled='true'],
    .forget-confirm [aria-disabled='true'],
    .retry[aria-disabled='true'],
    .export[aria-disabled='true'] {
      color: GrayText;
      border-color: GrayText;
    }
  }
  .forget-confirm {
    display: flex;
    flex-wrap: wrap;
    gap: 0.75rem;
    align-items: center;
  }
  /* The question may wrap; its two answers go to the next line together. */
  .forget-confirm .choices {
    display: flex;
    gap: 0.75rem;
    align-items: center;
  }

  .kept {
    list-style: none;
    padding: 0;
    margin: 0.6rem 0 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 0.8rem;
  }
  .kept li {
    display: grid;
    gap: 0.25rem;
    align-content: start;
  }

  main {
    max-width: var(--page-narrow);
    margin-inline: auto;
    padding: 1rem var(--gutter);
  }

  h1 {
    margin: 0.25rem 0 1rem;
  }

  /* Every box says what it is in the same voice, so the page reads as a list
     of things rather than a wall. */
  h2 {
    /* The body's size, told apart by weight: ten of these down a page at a
       step up would be ten headlines shouting over the settings. */
    font-size: var(--text-base);
    margin: 0;
  }
  h2 + .small {
    margin-top: 0.25rem;
  }
  .panel form,
  .panel .exchange {
    display: grid;
    gap: 0.4rem;
  }
  .panel {
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 0.9rem 1rem;
    margin-bottom: 1rem;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 0.75rem;
    align-items: center;
    justify-content: space-between;
  }
  /* A label in a row wraps onto a line of its own first; only one longer
     than the whole card then breaks inside, instead of setting the row's
     width and pushing the card off the screen. Japanese is the interface
     whose labels run that long without a space. */
  :global(:root:lang(ja)) .row > :is(.check, .upload) {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .muted {
    color: var(--muted);
  }
  /* What a setting is for, in a sentence. A sentence that runs the width of
     this page is one the eye loses its place in. */
  .small {
    font-size: var(--text-sm);
    margin: 0.4rem 0 0;
    max-width: 68ch;
    text-wrap: pretty;
  }
  /* The box and its words are one control: pressing either works, so they
     have to sit on one line and stay together. */
  /* The box and its words are one control: pressing either works, so they
     have to sit on one line and stay together. The block padding is what
     makes that one control tall enough to press - the words alone came to
     twenty pixels, and the box inside them to seventeen. */
  .check {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    padding-block: 0.35rem;
    margin-inline-end: 0.6rem;
    cursor: pointer;
  }
  /* A wrapping label would otherwise take its share of the squeeze out of
     the box and leave it narrower than it is tall. */
  .check input {
    flex: none;
  }
  button.on {
    border-color: var(--accent);
    color: var(--accent);
  }

  textarea {
    font: inherit;
    color: inherit;
    background: var(--bg);
    border: 1px solid var(--edge);
    border-radius: var(--radius);
    padding: 0.5rem 0.7rem;
    resize: vertical;
  }
  select {
    font: inherit;
    color: var(--text);
    background-color: var(--bg);
    border: 1px solid var(--edge);
    border-radius: var(--radius);
    padding: 0.25rem var(--select-arrow-room) 0.25rem 0.4rem;
  }
  input[type='number'] {
    width: 6rem;
  }
  .exchange {
    display: grid;
    gap: 0.4rem;
  }
  .upload {
    cursor: pointer;
    border: 1px solid var(--edge);
    border-radius: var(--radius);
    padding: 0.45rem 0.8rem;
    background: var(--surface);
  }
  .upload input {
    display: none;
  }
  .files {
    list-style: none;
    margin: 0.4rem 0 0;
    padding: 0;
    display: grid;
    gap: 0.25rem;
  }
  .files li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0.5rem;
  }
  /* Beside a file name rather than in a row of its own, so eleven shards do
     not become eleven full-width buttons. */
  .files button {
    padding: 0.1rem 0.45rem;
    font-size: var(--text-sm);
  }

  /* On a phone the line you are trying to remember needs the whole width;
     the two controls that qualify it go under it. */
  @media (max-width: 640px) {
    main {
      padding: 0.9rem var(--gutter);
    }
    .panel {
      padding: 0.8rem 0.9rem;
    }
  }

  /* A version is a quiet line until there is a newer one to offer, and then
     it is the first thing on the page. */
  .version .row,
  .quit .row {
    align-items: flex-start;
    gap: 1rem;
    flex-wrap: nowrap;
  }
  .version .row > div,
  .quit .row > div {
    flex: 1;
    min-width: 0;
  }
  .version.offer {
    border-color: var(--accent);
  }

  /* The one switch a reader is ever likely to touch, so it reads as one:
     what it does on the left, what it costs on the button. */
  .switch .row {
    align-items: flex-start;
    gap: 1rem;
    flex-wrap: nowrap;
  }
  /* The words take what is left; the switch stays where a switch goes. */
  .switch .row > div {
    flex: 1;
    min-width: 0;
  }
  .switch button {
    flex: none;
    white-space: nowrap;
  }
  .switch button.on {
    color: var(--accent);
    border-color: var(--accent);
  }

  .meter {
    position: relative;
    margin-top: 0.6rem;
    background: var(--bg);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    font-size: var(--text-xs);
    /* Counts here climb while a download runs. */
    font-variant-numeric: tabular-nums;
    padding: 0.2rem 0.5rem;
    overflow: hidden;
  }
  .meter::before {
    content: '';
    position: absolute;
    inset: 0 auto 0 0;
    width: var(--done);
    background: rgb(var(--accent-rgb) / 35%);
  }
  @media (prefers-reduced-motion: no-preference) {
    .meter::before {
      transition: width 200ms linear;
    }
  }
  .meter span {
    position: relative;
  }

  .advanced {
    margin-bottom: 1rem;
    color: var(--muted);
    font-size: var(--text-md);
    max-width: 68ch;
  }
  .advanced summary {
    cursor: pointer;
    padding: 0.4rem 0;
  }
  .advanced :global(strong) {
    color: var(--text);
  }
  /* A tap target, as in ErrorNote: 2.75rem is 44px at the default size. */
  .failure summary {
    cursor: pointer;
    width: fit-content;
    box-sizing: border-box;
    min-height: 2.75rem;
    padding-block: 0.6rem;
    padding-inline-end: 0.75rem;
  }
  .failure details p {
    margin: 0;
  }
</style>
