<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { session } from "#lib/session/session.svelte.ts";
  import { sshCommand } from "#lib/workspaces/direct-ssh.ts";
  import type { Workspace } from "#lib/workspaces/model.ts";
  import "#lib/theme/controls.css";

  // How to reach a workspace with direct SSH on: the host entry Puddle wrote carries the user, the
  // key and the bridge, so the command is all there is. Shown only on the computer Puddle runs on,
  // where that entry lives.
  let { workspace }: { workspace: Workspace } = $props();

  const command = $derived(sshCommand(workspace.id));
  let copied = $state(false);

  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
      copied = true;
    } catch {
      copied = false;
    }
  }
</script>

{#if workspace.direct_ssh && !session.isRemote}
  <div class="ssh" data-testid="ssh-command">
    <div class="row">
      <code class="mono">{command}</code>
      <button
        type="button"
        class="btn"
        aria-label="Copy ssh command"
        onclick={() => void copy()}
      >
        {copied ? "Copied" : "Copy"}
      </button>
    </div>
    <span class="note">
      {workspace.status === "running"
        ? "Needs Puddle running on this computer."
        : "Opens when the workspace starts."}
    </span>
  </div>
{/if}

<style>
  .ssh {
    display: grid;
    gap: var(--space-1);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }
  code {
    overflow-wrap: anywhere;
  }
  .note {
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
</style>
