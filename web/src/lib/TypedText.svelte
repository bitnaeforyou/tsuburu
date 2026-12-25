<script lang="ts">
  import { contentTag, tAround, type Key } from './i18n.svelte'

  /// An interface sentence that says back what the reader typed. The typed
  /// part carries the `lang` of its script, so a Hangul query under the
  /// Japanese interface keeps whole words instead of breaking between
  /// syllables. `values` fills the sentence's other placeholders.
  let {
    key,
    name,
    text,
    values = {},
  }: { key: Key; name: string; text: string; values?: Record<string, string | number> } = $props()

  const parts = $derived(tAround(key, name, { ...values, [name]: text }))
</script>

{parts[0]}<span class="content-lang" lang={contentTag(text)}>{text}</span>{parts[1]}
