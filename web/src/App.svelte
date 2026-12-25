<script lang="ts">
  import { parse, type Route } from './lib/router'
  import { kept } from './lib/kept'
  import Search from './routes/Search.svelte'
  import Gallery from './routes/Gallery.svelte'
  import Favorites from './routes/Favorites.svelte'
  import History from './routes/History.svelte'
  import Settings from './routes/Settings.svelte'
  import Artist from './routes/Artist.svelte'
  import Downloads from './routes/Downloads.svelte'
  import Keyword from './routes/Keyword.svelte'
  import AgeGate from './lib/AgeGate.svelte'
  import { i18n } from './lib/i18n.svelte'
  import { stopHiddenModel } from './lib/meaning'
  import { keepPlace } from './lib/place'

  let route = $state<Route>(parse(location.hash))

  // Screen readers and hyphenation both go by this.
  $effect(() => {
    document.documentElement.lang = i18n.locale
  })
  let confirmed = $state(kept('tsuburu.age') === 'ok')

  $effect(() => {
    stopHiddenModel().catch((cause) => console.warn('the hidden meaning model could not be switched off', cause))
  })

  $effect(() => {
    const onHash = () => (route = parse(location.hash))
    addEventListener('hashchange', onHash)
    return () => removeEventListener('hashchange', onHash)
  })

  // Every screen but a work is a list of works, or a screen that leads to
  // one, and each history entry keeps its own place. Read per entry, so it
  // runs again on every address.
  $effect(() => {
    if (!confirmed || route.name === 'gallery') return
    return keepPlace()
  })
</script>

{#if !confirmed}
  <AgeGate onconfirm={() => (confirmed = true)} />
{:else if route.name === 'gallery'}
  <Gallery id={route.id} startPage={route.page} />
{:else if route.name === 'favorites'}
  <Favorites />
{:else if route.name === 'history'}
  <History />
{:else if route.name === 'settings'}
  <Settings />
{:else if route.name === 'artist'}
  <Artist artist={route.artist} />
{:else if route.name === 'series'}
  <Artist artist={route.series} namespace="series" />
{:else if route.name === 'downloads'}
  <Downloads />
{:else if route.name === 'keyword'}
  <Keyword word={route.word} />
{:else}
  <Search params={route} />
{/if}
