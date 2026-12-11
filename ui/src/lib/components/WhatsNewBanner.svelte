<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import {
    whatsNew as defaultStore,
    type WhatsNew,
  } from "#lib/stores/whats-new.svelte.ts";
  import { releaseNotesUrl } from "#lib/whats-new.ts";
  import "#lib/theme/controls.css";

  // Shown once after an update: the version, and a link to its notes on GitHub (nothing is fetched).
  let {
    store = defaultStore,
  }: { store?: Pick<WhatsNew, "announced" | "dismiss"> } = $props();
</script>

{#if false && store.announced}
  <div class="whats-new" role="status">
    <p>
      Puddle updated to {store.announced}.
      <a
        href={releaseNotesUrl(store.announced)}
        target="_blank"
        rel="noopener noreferrer"
      >
        See what's new
      </a>
    </p>
    <button type="button" class="btn" onclick={() => store.dismiss()}>
      Dismiss
    </button>
  </div>
{/if}

<style>
  .whats-new {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2) var(--space-4);
    padding: var(--space-2) var(--space-8);
    background: var(--color-surface-raised);
    border-bottom: 1px solid var(--color-border-subtle);
    color: var(--color-text);
  }
  p {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
</style>
