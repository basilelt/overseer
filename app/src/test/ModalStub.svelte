<script lang="ts">
  import type { Snippet } from 'svelte';
  let { title, children }: { title: string; onclose?: () => void; width?: number; children: Snippet } = $props();
</script>

<div class="modal" role="dialog" aria-label={title}>{@render children()}</div>
