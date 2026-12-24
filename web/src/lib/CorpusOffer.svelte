<script lang="ts">
  import { untrack } from 'svelte'
  import * as api from './api'
  import { MESSAGES, t, number, type Key } from './i18n.svelte'
  import { keep, kept } from './kept'
  import { megabytes, minutesLeft, secondsLeft } from './corpus'

  let {
    /// Whether saying no should be remembered.
    ///
    /// The offer on the way in is asked once; a reader who said no is not
    /// asked again on every start. The one beside dialogue results is a
    /// standing suggestion at the moment it is most use - the results are
    /// thin because the corpus is not in - so it stays.
    ask = false,
    /// Settings: always there, saying what is in and offering whatever has
    /// been published since, rather than gone once the corpus is in.
    standing = false,
    /// Told when a fetch this offer is watching makes dialogue searchable:
    /// the first works coming in, and the fetch ending. The screen asks
    /// again whether there is dialogue to search.
    onready,
    /// Whether the offer is on screen offering something, so a screen that
    /// points at it can stop pointing when it is not there. Left unset until
    /// the offer knows.
    offering = $bindable(),
  }: { ask?: boolean; standing?: boolean; onready?: () => void; offering?: boolean } = $props()

  const ASKED = 'tsuburu.corpus.asked'

  let corpus = $state<api.CorpusState | null>(null)
  let dismissed = $state(false)
  /// The state could not be asked for.
  let unreachable = $state(false)
  /// Told to get out of the way while it fetches. The download goes on, and
  /// so does saying how far it has got - in one line rather than a panel.
  let tucked = $state(false)

  function remember() {
    // A private window forgets; being asked twice is not a fault.
    if (ask) keep(ASKED, 'yes')
  }

  // Read once: a reader who said yes here goes on seeing how far the fetch
  // has got, and only an answer from an earlier visit puts the offer away.
  // An offer built again (the scope switched and back) counts as a later
  // visit, so its panel goes; the fetch's progress stays in the dialogue
  // scope and in settings.
  const answeredBefore = kept(ASKED) === 'yes'

  $effect(() => {
    if (ask && answeredBefore) dismissed = true
  })

  /// Asked once, and then watched only while something is arriving.
  const watching = $derived(
    !dismissed && !(ask && answeredBefore) && (!corpus || corpus.state === 'fetching'),
  )

  // Watched only while there is something to watch. The poll's one
  // dependency used to be a prop that never changes, so pressing "not now",
  // or the corpus finishing, hid the banner and left a request a second
  // running for as long as the screen was open - two of them on the search
  // screen, which mounts this twice. It then hung off the state itself, and
  // every answer started the watch over with another request at once, so a
  // fetch was asked about back to back rather than once a second.
  $effect(() => {
    if (!watching) return
    void untrack(look)
    const timer = setInterval(() => void look(), 1000)
    return () => clearInterval(timer)
  })

  /// One look at a time: a state request slower than the interval would
  /// otherwise see `fetching` twice and say it ended twice.
  let looking = false

  async function look() {
    if (looking) return
    looking = true
    try {
      const was = corpus
      corpus = await api.corpusState()
      const ended = was?.state === 'fetching' && corpus.state !== 'fetching'
      const arrived = corpus.state === 'fetching' && !(was?.works ?? 0) && (corpus.works ?? 0) > 0
      if (ended || arrived) onready?.()
    } catch {
      unreachable = true
      dismissed = true
    } finally {
      looking = false
    }
  }

  async function yes() {
    remember()
    try {
      corpus = await api.fetchCorpus()
    } catch (cause) {
      corpus = {
        available: true,
        state: 'failed',
        error: cause instanceof Error ? cause.message : String(cause),
      }
    }
  }

  function no() {
    remember()
    dismissed = true
  }

  const share = $derived(
    corpus?.bytes_total ? (corpus.bytes_done ?? 0) / corpus.bytes_total : 0,
  )
  const left = $derived(
    secondsLeft(corpus?.bytes_done ?? 0, corpus?.bytes_total ?? 0, corpus?.seconds ?? 0),
  )
  /// What fetching has come to, as one line: how much of it, how big, how
  /// many works are searchable already, and how long is left.
  const progress = $derived(
    [
      t('corpus.progress', {
        percent: Math.floor(share * 100),
        done: number(megabytes(corpus?.bytes_done ?? 0)),
        total: number(megabytes(corpus?.bytes_total ?? 0)),
      }),
      t('corpus.searchable', { works: number(corpus?.works ?? 0) }),
      left === null ? t('corpus.timing') : t('corpus.left', { minutes: minutesLeft(left) }),
    ].join(' · '),
  )

  /// Why it failed, in the reader's language when the server named the
  /// reason, as `ErrorNote` does; otherwise the server's own words.
  const failure = $derived.by(() => {
    const named = corpus?.code ? (`error.code.${corpus.code}` as Key) : null
    if (named && named in MESSAGES) return t(named)
    return t('corpus.failed', { error: corpus?.error ?? '' })
  })

  /// In already, and nothing running: a program started again is idle
  /// either way, and this is the difference.
  const had = $derived(corpus?.state === 'idle' && (corpus.taken ?? 0) > 0)

  // Nothing to offer if the build cannot fetch, or the corpus is already in -
  // except in settings, which is where to look for what is in.
  const offers = $derived(
    !dismissed &&
      corpus?.available === true &&
      (standing || (corpus.state !== 'ready' && !had)),
  )
  // An offer that could not ask does not know whether this build can fetch,
  // and must not be taken to say it cannot.
  $effect(() => {
    if (unreachable) offering = undefined
    else if (corpus || dismissed) offering = offers
  })
</script>

{#if offers && corpus && tucked && corpus.state === 'fetching'}
  <div class="meter alone" style:--done={`${share * 100}%`} role="status">
    <span>{t('corpus.titleShort')} · {progress}</span>
  </div>
{:else if offers && corpus}
  <div class="offer" role="status">
    <div class="what">
      <strong>{t('corpus.title')}</strong>
      <p>{t('corpus.note')}</p>
      {#if corpus.state === 'failed'}
        <p class="bad">{failure}</p>
      {/if}
    </div>

    {#if standing && corpus.state === 'ready'}
      <p class="small">{t('corpus.updated', { works: number(corpus.works ?? 0) })}</p>
      <button class="carry" onclick={yes}>{t('corpus.update')}</button>
    {:else if standing && had}
      <p class="small">{t('corpus.have', { n: number(corpus.taken ?? 0) })}</p>
      <button class="carry" onclick={yes}>{t('corpus.update')}</button>
    {:else if corpus.state === 'fetching'}
      <div class="meter" style:--done={`${share * 100}%`}>
        <span>{progress}</span>
      </div>
      {#if !standing}
        <button class="carry" onclick={() => (tucked = true)}>{t('corpus.background')}</button>
      {/if}
    {:else}
      <div class="answers">
        <button class="primary" onclick={yes}>
          {corpus.state === 'failed' ? t('corpus.again') : t('corpus.get')}
        </button>
        {#if ask}
          <button onclick={no}>{t('corpus.later')}</button>
        {/if}
      </div>
    {/if}
  </div>
{/if}

<style>
  .offer {
    margin: 0 0 1rem;
    padding: 0.9rem 1rem;
    background: var(--surface);
    border: 1px solid var(--accent);
    border-radius: var(--radius);
    display: grid;
    gap: 0.6rem;
  }
  .what p {
    margin: 0.35rem 0 0;
    color: var(--muted);
    font-size: var(--text-sm);
    max-width: 68ch;
    text-wrap: pretty;
  }
  .bad {
    color: var(--danger);
  }
  .answers {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    /* Buttons are the width of what they say, not of the panel. */
    justify-self: start;
  }
  .meter {
    position: relative;
    background: var(--bg);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
    padding: 0.2rem 0.5rem;
    overflow: hidden;
  }
  .meter::before {
    content: '';
    position: absolute;
    inset: 0 auto 0 0;
    width: var(--done);
    background: color-mix(in srgb, var(--accent) 35%, transparent);
  }
  @media (prefers-reduced-motion: no-preference) {
    .meter::before {
      transition: width 200ms linear;
    }
  }
  .meter span {
    position: relative;
  }
  .meter.alone {
    margin: 0 0 1rem;
    font-size: var(--text-sm);
    padding: 0.35rem 0.6rem;
  }
  .carry {
    justify-self: start;
  }
  .small {
    margin: 0;
    font-size: var(--text-sm);
  }

</style>
