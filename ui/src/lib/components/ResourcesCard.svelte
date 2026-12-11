<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { WorkspaceUsageStore } from "#lib/stores/workspace-usage.svelte.ts";
  import type { Workspace } from "#lib/workspaces/model.ts";
  import {
    diskPercent,
    diskLabel,
    formatMib,
    isDown,
    rootDiskLabel,
  } from "#lib/workspaces/model.ts";
  import { cpuBar, figureBar, vcpus } from "#lib/workspaces/usage.ts";

  let {
    workspace,
    store = new WorkspaceUsageStore(),
  }: { workspace: Workspace; store?: WorkspaceUsageStore } = $props();

  const running = $derived(workspace.status === "running");
  const down = $derived(isDown(workspace.status));
  const id = $derived(workspace.id);
  $effect(() => store.watch(id, running));

  // The figures belong to a running workspace: a stopped one never shows a last-known value.
  const usage = $derived(running ? store.usage : null);
  const cpu = $derived(usage ? cpuBar(usage) : null);
  const memory = $derived(usage ? figureBar(usage.memory) : null);
  const root = $derived(usage ? figureBar(usage.root_disk) : null);
  const cpus = $derived(store.usage?.cpus ?? null);
  const volume = $derived(diskPercent(workspace, "volume"));
  const rootHost = $derived(diskPercent(workspace, "root"));
</script>

<section class="card" aria-labelledby="res-h" data-testid="resources">
  <h2 id="res-h">Resources</h2>
  <ul class="rows">
    <li>
      <span class="name">CPU</span>
      {#if down}
        <span class="text" data-testid="cpu-text">
          Off{cpus === null ? "" : `, ${vcpus(cpus)}`}
        </span>
      {:else if cpu}
        <progress max="100" value={cpu.percent} aria-label="CPU use"></progress>
        <span class="text" data-testid="cpu-text">{cpu.label}</span>
      {:else}
        <span class="text muted" data-testid="cpu-text">
          {running ? "Not available" : "Not running yet"}
        </span>
      {/if}
    </li>
    <li>
      <span class="name">Memory</span>
      {#if down}
        <span class="text" data-testid="memory-text">
          Off, {formatMib(workspace.memory_mib)}
        </span>
      {:else if memory}
        <progress max="100" value={memory.percent} aria-label="Memory use"
        ></progress>
        <span class="text" data-testid="memory-text">{memory.label}</span>
      {:else}
        <span class="text muted" data-testid="memory-text">
          {usage ? "Waiting for the guest to report it" : "Not available"}
        </span>
      {/if}
    </li>
    <li>
      <span class="name">Root disk</span>
      {#if running && root}
        <progress max="100" value={root.percent} aria-label="Root disk use"
        ></progress>
        <span class="text" data-testid="root-text">{root.label}</span>
      {:else if rootHost !== null}
        <progress
          class:stale={running}
          max="100"
          value={rootHost}
          aria-label="Root disk use on this computer"
        ></progress>
        <span class="text" data-testid="root-text">
          {rootDiskLabel(workspace)}
          <span class="muted">
            (what the image takes on this computer{running
              ? "; the guest has not reported its own figure"
              : ""})
          </span>
        </span>
      {:else}
        <span class="text muted" data-testid="root-text">Not available</span>
      {/if}
    </li>
    <li>
      <span class="name">Volume</span>
      {#if volume !== null}
        <progress max="100" value={volume} aria-label="Volume use"></progress>
      {/if}
      <span class="text" data-testid="volume-text">
        {diskLabel(workspace)}
        <span class="muted">
          (what the image takes on this computer: it only drops after Reclaim
          space)
        </span>
      </span>
    </li>
  </ul>
</section>

<style>
  .card {
    container-type: inline-size;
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
    margin: 0;
  }
  .rows {
    display: grid;
    gap: var(--space-3);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: grid;
    grid-template-columns: 6rem minmax(6rem, 14rem) minmax(0, 1fr);
    align-items: center;
    gap: var(--space-3);
  }
  .name {
    font-weight: 600;
  }
  progress {
    width: 100%;
  }
  .stale {
    opacity: 0.5;
  }
  .text {
    overflow-wrap: anywhere;
    grid-column: 3;
  }
  li > .text:nth-child(2) {
    grid-column: 2 / -1;
  }
  .muted {
    color: var(--color-text-muted);
  }
  /* The rows stack when the card, not the window, is narrow: a large text size makes a wide window a narrow card. */
  @container (max-width: 48rem) {
    li {
      grid-template-columns: minmax(0, 1fr);
    }
    .text,
    li > .text:nth-child(2) {
      grid-column: 1;
    }
  }
</style>
