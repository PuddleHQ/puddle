<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import {
    crashNotice as defaultStore,
    crashNoticeText,
    type CrashNoticeStore,
  } from "#lib/stores/crash-notice.svelte.ts";
  import { absoluteTime } from "#lib/format/relative-time.ts";
  import { exportLogBundle } from "#lib/settings/logs.ts";
  import "#lib/theme/controls.css";

  // Shown once at the first launch after a crash or a failed start: what happened, when, and a
  // button for the log bundle (it carries the crash files) to attach to a bug report.
  let {
    store = defaultStore,
  }: { store?: Pick<CrashNoticeStore, "notice" | "dismiss"> } = $props();

  let busy = $state(false);
  let outcome = $state<string | null>(null);

  async function exportBundle() {
    busy = true;
    outcome = null;
    const result = await exportLogBundle();
    busy = false;
    outcome = result.ok
      ? `Saved ${result.name} to your downloads.`
      : `The log bundle could not be made: ${result.reason}`;
  }
</script>

{#if store.notice}
  <div class="crash-notice" role="status" data-testid="crash-notice">
    <p>
      {crashNoticeText(store.notice, absoluteTime(store.notice.at_ms))}
      {#if outcome}<span data-testid="crash-notice-outcome">
          {outcome}
        </span>{/if}
    </p>
    <div class="actions">
      <button
        type="button"
        class="btn"
        data-testid="crash-notice-export"
        disabled={busy}
        onclick={() => void exportBundle()}
      >
        {busy ? "Exporting…" : "Export log bundle"}
      </button>
      <button
        type="button"
        class="btn"
        data-testid="crash-notice-dismiss"
        onclick={() => void store.dismiss()}
      >
        Dismiss
      </button>
    </div>
  </div>
{/if}

<style>
  .crash-notice {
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
  .actions {
    display: flex;
    gap: var(--space-2);
  }
  @media (max-width: 760px) {
    .crash-notice {
      padding: var(--space-2) var(--space-4);
    }
  }
</style>
