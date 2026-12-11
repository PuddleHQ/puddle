<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import LoadNotice from "#lib/components/LoadNotice.svelte";
  import { onMount } from "svelte";
  import Plus from "@lucide/svelte/icons/plus";
  import ImageDownloadStep from "#lib/components/ImageDownloadStep.svelte";
  import OrphanVolumesNotice from "#lib/components/OrphanVolumesNotice.svelte";
  import CreateWorkspaceForm from "#lib/components/CreateWorkspaceForm.svelte";
  import WorkspaceRow from "#lib/components/WorkspaceRow.svelte";
  import { orphanVolumes } from "#lib/stores/orphan-volumes.svelte.ts";
  import { pending } from "#lib/stores/pending.svelte.ts";
  import { workspaceActions as actions } from "#lib/stores/workspace-actions.svelte.ts";
  import { workspaces } from "#lib/stores/workspaces.svelte.ts";
  import { workspaceSort } from "#lib/stores/workspace-sort.svelte.ts";
  import {
    filterWorkspaces,
    orderWorkspaces,
    SORT_ORDERS,
    type SortOrder,
  } from "#lib/workspaces/list-view.ts";
  import "#lib/theme/controls.css";

  let now = $state(Date.now());

  onMount(() => {
    const clock = setInterval(() => {
      now = Date.now();
    }, 30_000);
    const stopOrphans = orphanVolumes.start();
    void workspaceSort.init();
    return () => {
      clearInterval(clock);
      stopOrphans();
    };
  });

  let creatingScratch = $state(false);
  async function scratch() {
    creatingScratch = true;
    try {
      await actions.createScratch();
    } finally {
      creatingScratch = false;
    }
  }

  const waitingBy = $derived.by(() => {
    const counts: Record<string, number> = {};
    for (const row of pending.rows)
      counts[row.request.workspace] = (counts[row.request.workspace] ?? 0) + 1;
    return counts;
  });
  let typed = $state("");
  let filterBox = $state<HTMLInputElement>();
  const shown = $derived(
    orderWorkspaces(
      filterWorkspaces(workspaces.list, typed),
      workspaceSort.order,
    ),
  );

  function chooseSort(event: Event) {
    void workspaceSort.choose(
      (event.currentTarget as HTMLSelectElement).value as SortOrder,
    );
  }

  function onKeydown(event: KeyboardEvent) {
    if (
      event.key !== "/" ||
      event.defaultPrevented ||
      event.ctrlKey ||
      event.metaKey ||
      event.altKey
    )
      return;
    const target = event.target instanceof HTMLElement ? event.target : null;
    if (target?.closest("input, textarea, select, [contenteditable='true']"))
      return;
    if (document.querySelector('[role="dialog"], [role="alertdialog"]')) return;
    if (!filterBox) return;
    event.preventDefault();
    filterBox.focus();
  }
  const running = $derived(
    workspaces.list.filter((w) => w.status === "running").length,
  );
</script>

<svelte:window onkeydown={onKeydown} />

<div class="head">
  <div>
    <h1>Workspaces</h1>
    {#if workspaces.status === "ready" && workspaces.list.length > 0}
      <p class="sub">
        {workspaces.list.length}
        {workspaces.list.length === 1 ? "workspace" : "workspaces"}, {running} running
      </p>
    {/if}
  </div>
  {#if workspaces.status === "ready"}
    <div class="buttons">
      {#if workspaces.list.length > 0}
        <button
          type="button"
          class="btn primary"
          onclick={() => actions.openCreate()}
        >
          <Plus aria-hidden="true" size={16} />New workspace
        </button>
      {/if}
      <button
        type="button"
        class="btn"
        disabled={creatingScratch}
        title="A workspace with an empty disk and no repository, ready at once"
        onclick={scratch}
      >
        Scratch
      </button>
    </div>
  {/if}
</div>

<OrphanVolumesNotice store={orphanVolumes} />

{#if workspaces.status === "ready" && workspaces.loadError}
  <LoadNotice what="the workspaces" message={workspaces.loadError} stale />
{/if}

{#if workspaces.status === "loading"}
  <p class="muted">Loading workspaces&hellip;</p>
{:else if workspaces.status === "failed"}
  <LoadNotice what="the workspaces" message={workspaces.loadError} />
{:else if workspaces.list.length === 0}
  <!-- The first workspace gets the whole form, like every later one, under the page's h1. -->
  <ImageDownloadStep />
  <CreateWorkspaceForm embedded />
{:else}
  <div class="tools">
    <label class="find">
      <span class="visually-hidden">Filter workspaces</span>
      <input
        type="search"
        class="find-input"
        bind:this={filterBox}
        bind:value={typed}
        placeholder="Filter by name or repository (press /)"
        autocomplete="off"
        spellcheck="false"
      />
    </label>
    <label class="sort">
      Sort
      <select value={workspaceSort.order} onchange={chooseSort}>
        {#each SORT_ORDERS as order (order.value)}
          <option value={order.value}>{order.label}</option>
        {/each}
      </select>
    </label>
  </div>
  <div class="columns" aria-hidden="true">
    <span>State</span><span>Name</span><span>Repository</span><span>
      Disk
    </span><span class="waiting">Waiting</span><span></span>
  </div>
  {#if shown.length === 0}
    <p class="muted" role="status">
      No workspace matches &ldquo;{typed.trim()}&rdquo;.
      <button type="button" class="btn" onclick={() => (typed = "")}>
        Clear filter
      </button>
    </p>
  {/if}
  <ul class="rows" aria-label="Workspaces">
    {#each shown as workspace (workspace.id)}
      <li>
        <WorkspaceRow
          {workspace}
          {now}
          waiting={waitingBy[workspace.id] ?? 0}
          progress={workspaces.progress[workspace.id]}
          oom={workspaces.oom[workspace.id]}
          tools={workspaces.tools[workspace.id]}
          onStart={actions.start}
          onStop={actions.stop}
          onConnect={actions.connect}
          onRename={actions.openRename}
          onDelete={actions.askDelete}
          onDismiss={actions.dismissProgress}
        />
      </li>
    {/each}
  </ul>
{/if}

<style>
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    justify-content: space-between;
    gap: var(--space-4);
    margin-bottom: var(--space-4);
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .tools {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
    margin-bottom: var(--space-3);
  }
  .find {
    flex: 1 1 14rem;
  }
  .find-input {
    width: 100%;
  }
  .sort {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    color: var(--color-text-muted);
  }
  .sub,
  .muted {
    margin: 0;
    color: var(--color-text-muted);
  }
  .rows,
  .columns {
    --workspace-columns: 8.5rem minmax(7rem, 1fr) minmax(8rem, 1.5fr) 10.5rem
      4rem 9.5rem;
  }
  .columns {
    display: grid;
    grid-template-columns: var(--workspace-columns);
    gap: var(--space-3);
    padding: var(--space-1) var(--space-3);
    border-bottom: 1px solid var(--color-border);
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }
  .columns .waiting {
    text-align: end;
  }
  @media (max-width: 60rem) {
    .columns {
      display: none;
    }
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
  }
</style>
