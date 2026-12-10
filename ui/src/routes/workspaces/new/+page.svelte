<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { untrack } from "svelte";
  import { goto } from "$app/navigation";
  import { page } from "$app/state";
  import CreateWorkspaceForm from "#lib/components/CreateWorkspaceForm.svelte";
  import { parsePushBlock } from "#lib/repos/model.ts";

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
</script>

<CreateWorkspaceForm
  {prefill}
  {empty}
  onCreated={(workspace) =>
    void goto(
      prefill
        ? `/workspaces/${encodeURIComponent(workspace.id)}`
        : "/workspaces",
    )}
  onCancel={() => void goto("/workspaces")}
/>
