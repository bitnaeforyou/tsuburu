<script lang="ts">
  /// Stands in for the corpus offer, so a screen's test can see where it is
  /// placed and which kind it is without the offer asking the server.
  let { ask = false, standing = false }: { ask?: boolean; standing?: boolean; onready?: () => void } =
    $props()
</script>

<div data-testid="corpus-offer" data-ask={String(ask)} data-standing={String(standing)}></div>
