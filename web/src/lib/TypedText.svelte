<script lang="ts">
  import { contentTag, tAround, type Key } from './i18n.svelte'

  /// An interface sentence that says back what the reader typed. The typed
  /// part carries the `lang` of its script, so a Hangul query under the
  /// Japanese interface keeps whole words instead of breaking between
  /// syllables.
  let { key, name, text }: { key: Key; name: string; text: string } = $props()

  const parts = $derived(tAround(key, name, { [name]: text }))
</script>

{parts[0]}<span class="content-lang" lang={contentTag(text)}>{text}</span>{parts[1]}
