<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { onMount } from "svelte";
  import Copy from "@lucide/svelte/icons/copy";
  import Pencil from "@lucide/svelte/icons/pencil";
  import LoadNotice from "#lib/components/LoadNotice.svelte";
  import { goto } from "$app/navigation";
  import { page } from "$app/state";
  import AttachButtons from "#lib/components/AttachButtons.svelte";
  import ProgressLine from "#lib/components/ProgressLine.svelte";
  import StatusChip from "#lib/components/StatusChip.svelte";
  import TrustedBadge from "#lib/components/TrustedBadge.svelte";
  import { pending } from "#lib/stores/pending.svelte.ts";
  import { workspaceActions as actions } from "#lib/stores/workspace-actions.svelte.ts";
  import { workspaces } from "#lib/stores/workspaces.svelte.ts";
  import { absoluteTime, relativeTime } from "#lib/format/relative-time.ts";
  import { toasts } from "#lib/stores/toasts.svelte.ts";
  import { accentStyle } from "#lib/theme/workspace-colours.ts";
  import { canRename, isDown, likeHref } from "#lib/workspaces/model.ts";
  import { activeTab, TABS, tabHref } from "#lib/workspaces/tabs.ts";
  import {
    PASTE_TABS,
    pastedFiles,
    uploadPasted,
  } from "#lib/workspaces/upload.ts";

  let { children } = $props();

  const id = $derived(page.params["id"] ?? "");
  const workspace = $derived(workspaces.list.find((w) => w.id === id));
  const current = $derived(activeTab(page.url.pathname, id));
  const waiting = $derived(
    pending.rows.filter((r) => r.request.workspace === workspace?.id).length,
  );

  let now = $state(Date.now());
  let copied = $state(false);
  onMount(() => {
    const clock = setInterval(() => {
      now = Date.now();
    }, 30_000);
    return () => clearInterval(clock);
  });

  async function copyId() {
    if (!workspace) return;
    try {
      await navigator.clipboard.writeText(workspace.id);
      copied = true;
    } catch {
      copied = false;
    }
  }

  // A Ctrl+V of files copied in the file manager puts them in the workspace (overview and terminal
  // only: a paste of text, or on another tab, is left alone).
  function onpaste(event: ClipboardEvent) {
    if (!workspace || !PASTE_TABS.includes(current)) return;
    const files = pastedFiles(event);
    if (files.length === 0) return;
    event.preventDefault();
    if (isDown(workspace.status)) {
      toasts.push("Start the workspace to paste files into it.", {
        tone: "error",
      });
      return;
    }
    void uploadPasted(workspace.id, files);
  }

  // A workspace that was here and is gone (deleted, here or elsewhere) takes you back to the list.
  // The layout outlives a move to another id, so what was seen is the id, not a flag.
  let seen = "";
  $effect(() => {
    if (workspace) seen = id;
    else if (seen === id && workspaces.status === "ready")
      void goto("/workspaces");
  });
</script>

<svelte:window {onpaste} />

{#if workspace}
  <div
    class="head"
    class:ws-accented={workspace.accent}
    style={accentStyle(workspace.accent)}
  >
    <div class="title">
      <p class="crumb"><a href="/workspaces">Workspaces</a> /</p>
      <h1>{workspace.name}</h1>
      <p class="created">
        Created
        <time
          datetime={new Date(workspace.created_at).toISOString()}
          title={absoluteTime(workspace.created_at)}
        >
          {relativeTime(workspace.created_at, now)}
        </time>
      </p>
    </div>
    <button
      type="button"
      class="btn rename"
      aria-label="Rename {workspace.name}"
      disabled={!canRename(workspace)}
      onclick={() => actions.openRename(workspace)}
    >
      <Pencil aria-hidden="true" size={16} />Rename
    </button>
    <a class="btn like" href={likeHref(workspace.id)}>
      <Copy aria-hidden="true" size={16} />New workspace like this
    </a>
    <button
      type="button"
      class="btn"
      title="Copy the workspace id: {workspace.id}"
      onclick={copyId}
    >
      <Copy aria-hidden="true" size={16} />{copied ? "Copied" : "Copy id"}
    </button>
    <StatusChip status={workspace.status} busy={workspace.busy} />
    {#if workspace.direct_ssh}<TrustedBadge />{/if}
    <div class="acts">
      <AttachButtons
        {workspace}
        onStart={actions.start}
        onStop={actions.stop}
        onConnect={actions.connect}
      />
    </div>
  </div>
  {#if workspace.settings_error}
    <p class="problem" role="alert">
      Puddle can't read this workspace's settings: {workspace.settings_error}
      Check them on the <a href="/settings">Settings</a> page.
    </p>
  {/if}
  <ProgressLine
    busy={workspace.busy}
    progress={workspaces.progress[workspace.id]}
    repositories={workspace.repositories}
    onDismiss={() => actions.dismissProgress(workspace)}
  />
  <nav class="tabs" aria-label="Workspace sections">
    {#each TABS as tab (tab.slug)}
      <a
        href={tabHref(workspace.id, tab.slug)}
        aria-current={current === tab.slug ? "page" : undefined}
      >
        {tab.label}
        {#if tab.slug === "" && waiting > 0}
          <span class="badge">
            <span aria-hidden="true">{waiting}</span>
            <span class="visually-hidden">{waiting} waiting</span>
          </span>
        {/if}
      </a>
    {/each}
  </nav>
  <!-- A page keeps its own state, so a move to another workspace must not reuse it. -->
  {#key id}
    {@render children()}
  {/key}
{:else if workspaces.status === "ready"}
  <h1>No such workspace</h1>
  <p class="muted">
    There is no workspace called <span class="mono">{id}</span>.
    <a href="/workspaces">Back to the workspaces</a>.
  </p>
{:else if workspaces.status === "failed"}
  <LoadNotice what="the workspace" message={workspaces.loadError} />
{:else}
  <p class="muted">Loading workspace&hellip;</p>
{/if}

<style>
  .head {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-3);
    margin-bottom: var(--space-3);
  }
  .head.ws-accented {
    padding-inline-start: var(--space-4);
  }
  .title {
    min-width: 0;
  }
  .crumb {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }
  .created {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }
  .problem {
    margin: 0 0 var(--space-3);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--color-border-subtle);
    border-inline-start: 3px solid var(--color-accent);
    background: var(--color-surface-raised);
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-inline-start: auto;
  }
  .tabs {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
    margin: var(--space-4) 0;
    border-bottom: 1px solid var(--color-border-subtle);
  }
  .tabs a {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-bottom: 3px solid transparent;
    color: var(--color-text);
    text-decoration: none;
  }
  .tabs a:hover {
    background: var(--color-surface-raised);
  }
  .tabs a[aria-current="page"] {
    border-bottom-color: var(--color-accent);
    font-weight: 600;
  }
  .badge {
    min-width: 1.5rem;
    padding: 0 var(--space-2);
    border-radius: var(--radius-pill);
    background: var(--color-accent);
    color: var(--color-accent-contrast);
    font-size: var(--text-sm);
    text-align: center;
  }
  .muted {
    color: var(--color-text-muted);
  }
</style>
