<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import WorkspaceSelect from "./WorkspaceSelect.svelte";
  import {
    runCheck as realCheck,
    verdictLine,
    type CheckResult,
    type RunCheck,
  } from "#lib/rules/check.ts";
  import "#lib/theme/controls.css";

  // Asks the rules what they would do for an address from a workspace, without making the request.
  let { run = realCheck }: { run?: RunCheck } = $props();

  const id = $props.id();
  let target = $state("");
  let workspace = $state("");
  let working = $state(false);
  let answer = $state<CheckResult | null>(null);

  async function check(event: SubmitEvent) {
    event.preventDefault();
    working = true;
    answer = null;
    answer = await run(target, workspace);
    working = false;
  }
</script>

<section class="check" aria-labelledby="{id}-title">
  <h2 id="{id}-title">Would this be allowed?</h2>
  <p class="hint">
    Ask the rules about an address. Nothing is requested and nothing is
    recorded. Only the host counts: rules ignore the port and the path. Local
    addresses and Puddle's own endpoints are refused before any rule, and the
    answer says so; add the port to check Puddle's endpoints. When a rule allows
    a name, Puddle looks it up from this computer and says if it resolves only
    to local addresses. Another network or a later DNS change can answer
    differently.
  </p>
  <form onsubmit={check}>
    <div class="field">
      <label for="{id}-target">Address</label>
      <input
        id="{id}-target"
        type="text"
        autocomplete="off"
        spellcheck="false"
        placeholder="for example https://api.github.com"
        bind:value={target}
      />
    </div>
    <div class="field">
      <label for="{id}-workspace">Asked from</label>
      <WorkspaceSelect id="{id}-workspace" bind:value={workspace} />
    </div>
    <button
      type="submit"
      class="btn"
      disabled={working || target.trim() === "" || workspace === ""}
    >
      Check
    </button>
  </form>
  <p class="answer" role="status">
    {#if answer?.ok}
      {verdictLine(answer.check)}
    {:else if answer}
      {answer.message}
    {/if}
  </p>
</section>

<style>
  .check {
    margin-bottom: var(--space-4);
  }
  .check h2,
  .hint,
  .answer {
    margin: 0 0 var(--space-2);
  }
  .hint {
    color: var(--color-text-muted);
    max-width: var(--page-reading-width);
  }
  form {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--space-3);
    margin-bottom: var(--space-2);
  }
  .field {
    display: grid;
    gap: var(--space-1);
  }
  .field label {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }
  .answer {
    min-height: 1.5em;
    overflow-wrap: anywhere;
  }
</style>
