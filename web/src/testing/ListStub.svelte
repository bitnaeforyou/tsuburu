<script lang="ts">
  // A list screen as far as the app around it can tell: links to works.
</script>

<main>
  {#each [777000001, 777000002, 777000003] as id (id)}
    <a href="#/g/{id}">{id}</a>
  {/each}
</main>
