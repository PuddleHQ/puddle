<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { onMount } from "svelte";
  import { goto } from "$app/navigation";
  import { page } from "$app/state";
  import WorkspaceSettingsTable from "#lib/components/WorkspaceSettingsTable.svelte";
  import { movedAnchor } from "#lib/workspaces/tabs.ts";

  // An old link to a group that left this page (`settings#local-destinations`) goes to its new home.
  onMount(() => {
    const moved = movedAnchor(page.params["id"] ?? "", window.location.hash);
    if (moved !== null) void goto(moved, { replaceState: true });
  });
</script>

<WorkspaceSettingsTable part="general" />
