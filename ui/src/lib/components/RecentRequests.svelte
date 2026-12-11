<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { NO_FILTER, toSearch } from "#lib/audit/filter.ts";
  import { describe, type RowView } from "#lib/audit/model.ts";
  import { relativeTime, absoluteTime } from "#lib/format/relative-time.ts";
  import { AuditStore } from "#lib/stores/audit.svelte.ts";
  import { live } from "#lib/stores/live.svelte.ts";

  // The last few connections one workspace made, allowed or denied, with a link to the whole log
  // filtered to it. Everything a record quotes from the guest is shown as text only.
  let { workspace }: { workspace: string } = $props();

  const LIMIT = 5;
  const store = new AuditStore({ source: live, pageSize: LIMIT });
  let now = $state(Date.now());

  const filter = $derived({
    ...NO_FILTER,
    workspace,
    type: "connection" as const,
    range: "all" as const,
  });
  const rows = $derived(
    store.entries.slice(0, LIMIT).map((e) => describe(e.record)),
  );

  onMount(() => {
    const stop = store.start();
    const clock = setInterval(() => {
      now = Date.now();
    }, 30_000);
    return () => {
      stop();
      clearInterval(clock);
    };
  });
  $effect(() => {
    const f = filter;
    // load reads and writes the store's own state: only the filter is a dependency.
    untrack(() => void store.load(f));
  });

  function line(row: RowView): string {
    return [row.destination, row.detail].filter((s) => s).join(", ");
  }
</script>

<section class="card" aria-labelledby="recent-h" data-testid="recent-requests">
  <h2 id="recent-h">Recent requests</h2>
  {#if store.status === "failed"}
    <p class="muted">Puddle couldn't read the recent requests.</p>
  {:else if store.status === "loading"}
    <p class="muted">Loading&hellip;</p>
  {:else if rows.length === 0}
    <p class="muted">Nothing has left this workspace yet.</p>
  {:else}
    <ul class="recent">
      {#each rows as row, i (i + ":" + row.ts)}
        <li>
          <span class="tone {row.outcome?.tone ?? 'neutral'}">
            {row.outcome?.label ?? row.type}
          </span>
          <span class="what mono" title={line(row)}>{line(row)}</span>
          <time
            class="muted"
            datetime={new Date(row.ts).toISOString()}
            title={absoluteTime(row.ts)}
          >
            {relativeTime(row.ts, now)}
          </time>
        </li>
      {/each}
    </ul>
  {/if}
  <p>
    <a
      class="link-block"
      href="/activity{toSearch({ ...NO_FILTER, workspace, range: 'all' })}"
    >
      All activity
    </a>
  </p>
</section>

<style>
  .card {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--color-surface);
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
  }
  h2 {
    font-size: var(--text-md);
  }
  p {
    margin: 0;
  }
  .muted {
    color: var(--color-text-muted);
  }
  .recent {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .recent li {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    gap: var(--space-3);
  }
  /* One line each: a long host is cut with an ellipsis (the full text is the title) instead of breaking. */
  .what {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .allow {
    color: var(--color-success);
  }
  .deny {
    color: var(--color-danger);
  }
</style>
