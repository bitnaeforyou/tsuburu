<script lang="ts">
  // A card as far as the list around it can tell: a link to its work.
  let { id }: { id: number } = $props()
</script>

<article><a href="#/g/{id}">{id}</a></article>
