<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  // The one line under a row whose click the click guard turned away (UI-137). `count` goes up on
  // every refusal; the line stays for a few seconds after the last one.
  let { count }: { count: number } = $props();

  const SHOWN_MS = 4000;
  let visible = $state(false);
  $effect(() => {
    if (count === 0) return;
    visible = true;
    const timer = setTimeout(() => {
      visible = false;
    }, SHOWN_MS);
    return () => clearTimeout(timer);
  });
</script>

{#if visible}
  <p class="refused" role="status">
    The list just moved. Check the row, then click again.
  </p>
{/if}

<style>
  .refused {
    grid-column: 1 / -1;
    margin: var(--space-2) 0 0;
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }
</style>
