<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { untrack } from "svelte";
  import { goto } from "$app/navigation";
  import { page } from "$app/state";
  import CreateWorkspaceForm from "#lib/components/CreateWorkspaceForm.svelte";
  import { parsePushBlock } from "#lib/repos/model.ts";
  import { WorkspaceSettings } from "#lib/stores/workspace-settings.svelte.ts";
  import { workspaces } from "#lib/stores/workspaces.svelte.ts";
  import { draftFromWorkspace, type LikeDraft } from "#lib/workspaces/draft.ts";

  // A repository to start from arrives as `?url=...&identity=...` ("Create a workspace for this").
  // Taken once: the form keeps editing its own rows after that.
  const prefill = $derived.by(() => {
    const url = page.url.searchParams.get("url");
    const identity = Number(page.url.searchParams.get("identity"));
    if (!url) return null;
    return {
      url,
      identity: Number.isInteger(identity) && identity > 0 ? identity : null,
      pushBlock: parsePushBlock(page.url.searchParams.get("push_block")),
    };
  });
  // `?empty=1` opens the form with no repository row (a scratch workspace).
  const empty = untrack(() => page.url.searchParams.get("empty") === "1");

  // `?like=<id>` opens the form filled from that workspace ("New workspace like this"). Taken once,
  // when the workspace list is known and the workspace's own CPU count was read.
  const likeId = untrack(() => page.url.searchParams.get("like"));
  const source = $derived(
    likeId === null ? undefined : workspaces.list.find((w) => w.id === likeId),
  );
  let like = $state.raw<LikeDraft | null>(null);
  let cpusUnread = $state(false);
  let started = false;
  $effect(() => {
    if (likeId === null || started || !source) return;
    started = true;
    const own = new WorkspaceSettings();
    void own.load(likeId, true).then(() => {
      cpusUnread = own.status !== "ready";
      like = draftFromWorkspace(
        source,
        workspaces.list,
        own.overrides?.cpus ?? null,
      );
    });
  });
</script>

{#if likeId !== null && like === null}
  {#if workspaces.status === "ready" && !source}
    <h1>No such workspace</h1>
    <p class="muted">
      There is no workspace to copy.
      <a href="/workspaces">Back to the workspaces</a>.
    </p>
  {:else if workspaces.status === "failed"}
    <h1>New workspace</h1>
    <p class="muted" role="alert">
      Puddle can't read the workspaces to copy one:
      {workspaces.loadError}
    </p>
  {:else}
    <p class="muted">Loading workspace&hellip;</p>
  {/if}
{:else}
  {#if cpusUnread}
    <p class="muted" role="status" id="new-ws-cpus-unread">
      Puddle could not read that workspace's CPU count, so the new one follows
      the default.
    </p>
  {/if}
  <CreateWorkspaceForm
    {prefill}
    {empty}
    {like}
    onCreated={(workspace) =>
      void goto(
        prefill || like
          ? `/workspaces/${encodeURIComponent(workspace.id)}`
          : "/workspaces",
      )}
    onCancel={() => void goto("/workspaces")}
  />
{/if}
