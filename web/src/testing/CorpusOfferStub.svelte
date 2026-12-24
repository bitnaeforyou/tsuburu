<script module lang="ts">
  /// How many offers have been built, so a test can tell one that stayed
  /// from one taken down and built again.
  export const built = { count: 0 }
  /// What every stub says about whether it is offering.
  export const stub = { offering: true }
</script>

<script lang="ts">
  /// Stands in for the corpus offer, so a screen's test can see where it is
  /// placed and which kind it is without the offer asking the server.
  let {
    ask = false,
    standing = false,
    onready,
    offering = $bindable(),
  }: { ask?: boolean; standing?: boolean; onready?: () => void; offering?: boolean } = $props()

  built.count += 1
  $effect(() => {
    offering = stub.offering
  })
</script>

<div data-testid="corpus-offer" data-ask={String(ask)} data-standing={String(standing)}>
  <button onclick={() => onready?.()}>stub: corpus ready</button>
</div>
