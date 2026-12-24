<script lang="ts">
  /// Stands in for the first-run strip, so a screen's test can press a chip
  /// or close it without the strip asking for the reading history.
  let { onpick, onclose }: { onpick: (query: string) => void; onclose?: () => void } = $props()
</script>

<button onclick={() => onpick('glasses')}>stub: first-run chip</button>
<button onclick={() => onclose?.()}>stub: first-run close</button>
