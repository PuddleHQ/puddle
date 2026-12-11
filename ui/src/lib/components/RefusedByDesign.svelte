<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { absoluteTime, relativeTime } from "#lib/format/relative-time.ts";
  import {
    REFUSED_LABELS,
    REFUSED_REASONS,
    REFUSED_SENTENCES,
    refusedActivityHref,
  } from "#lib/audit/refused.ts";
  import {
    refused as defaultStore,
    type RefusedStore,
  } from "#lib/stores/refused.svelte.ts";

  // What the workspace tried in the last hour that Puddle refuses by design: UDP other than DNS
  // and IPv6. Nothing shows when there is none.
  let {
    store = defaultStore,
    workspace,
    now,
  }: {
    store?: RefusedStore;
    /** The workspace's id. */
    workspace: string;
    now: number;
  } = $props();

  $effect(() => store.start(workspace));

  const shown = $derived(store.destinations);
  const reasons = $derived(
    REFUSED_REASONS.filter((r) => shown.some((d) => d.reason === r)),
  );
</script>

{#if shown.length > 0}
  <section class="block" aria-labelledby="refused-h">
    <h2 id="refused-h">Refused by design</h2>
    <p class="muted intro">
      In the last hour this workspace tried to reach these. Puddle refuses them
      whatever the rules say.
    </p>
    <div class="wrap">
      <table>
        <caption class="visually-hidden">
          Destinations refused by design
        </caption>
        <thead>
          <tr>
            <th scope="col">Destination</th>
            <th scope="col">Why</th>
            <th scope="col">Times</th>
            <th scope="col">Last seen</th>
          </tr>
        </thead>
        <tbody>
          {#each shown as row (row.reason + " " + row.destination)}
            <tr>
              <td class="mono">{row.destination}</td>
              <td>
                <b>{REFUSED_LABELS[row.reason]}.</b>
                {REFUSED_SENTENCES[row.reason]}
              </td>
              <td>{row.count}</td>
              <td>
                <time
                  datetime={new Date(row.lastSeen).toISOString()}
                  title={absoluteTime(row.lastSeen)}
                >
                  {relativeTime(row.lastSeen, now)}
                </time>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <p class="muted note">
      {#each reasons as reason, i (reason)}
        {#if i > 0}
          &middot;
        {/if}
        <a href={refusedActivityHref(workspace, reason)}>
          {REFUSED_LABELS[reason]} refusals in Activity
        </a>
      {/each}
    </p>
  </section>
{/if}

<style>
  .block {
    margin-bottom: var(--space-4);
    background: var(--color-surface);
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
  }
  h2 {
    padding: var(--space-3) var(--space-4);
    font-size: var(--text-md);
    border-bottom: 1px solid var(--color-border-subtle);
  }
  .muted {
    margin: 0;
    color: var(--color-text-muted);
  }
  .intro {
    padding: var(--space-3) var(--space-4) var(--space-2);
    font-size: var(--text-sm);
  }
  .note {
    padding: var(--space-2) var(--space-4) var(--space-3);
    font-size: var(--text-sm);
  }
  .wrap {
    overflow-x: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th,
  td {
    padding: var(--space-1) var(--space-3);
    text-align: start;
    border-bottom: 1px solid var(--color-border-subtle);
    vertical-align: top;
  }
  th {
    color: var(--color-text-muted);
    font-weight: 600;
  }
  .mono {
    overflow-wrap: anywhere;
  }
</style>
