<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import ImageDownloadStep from "#lib/components/ImageDownloadStep.svelte";
  import { workspaceActions as actions } from "#lib/stores/workspace-actions.svelte.ts";
  import { finishFlow } from "#lib/welcome/finish.ts";
  import StepHeading from "#lib/welcome/StepHeading.svelte";
  import { around } from "#lib/welcome/steps.ts";
  import "#lib/theme/controls.css";

  let leaving = $state(false);

  /** The flow ends here, and the user goes on to `to`. */
  async function finish(to = "/workspaces") {
    leaving = true;
    await finishFlow(to);
  }

  /** Ends the flow, then makes a scratch workspace and opens it; a running image download is joined. */
  async function scratch() {
    leaving = true;
    await finishFlow(null);
    await actions.createScratch();
    leaving = false;
  }
</script>

<StepHeading
  title="You're all set"
  lead="Puddle is ready. Start your first workspace now, or later from Workspaces."
/>

<ul class="where">
  <li>
    <b>Settings</b> holds every choice you made here: the editor, how Puddle reads
    HTTPS traffic, the look, and the system check.
  </li>
  <li><b>Rules</b> decide what a workspace may reach.</li>
  <li><b>Inbox</b> shows what is waiting for your answer.</li>
</ul>

<ImageDownloadStep />

<p class="body">
  Feedback is very welcome. Tell us what is unclear or missing in the issues of
  PuddleHQ/puddle on GitHub.
</p>

<div class="actions start">
  <button
    type="button"
    class="btn primary"
    disabled={leaving}
    title="A workspace with an empty disk and no repository, ready at once"
    onclick={() => void scratch()}
  >
    Scratch workspace
  </button>
  <button
    type="button"
    class="btn"
    disabled={leaving}
    onclick={() => void finish("/workspaces/new")}
  >
    From a repository
  </button>
</div>

<div class="actions">
  <a class="btn" href={around("done").back}>Back</a>
  <span class="grow"></span>
  <button
    type="button"
    class="btn"
    disabled={leaving}
    onclick={() => void finish()}
  >
    Open Puddle
  </button>
</div>

<style>
  .body,
  .where {
    margin: 0;
    color: var(--color-text-muted);
  }
  .where {
    padding-left: var(--space-4);
    display: grid;
    gap: var(--space-1);
  }
  .where b {
    color: var(--color-text);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  /* Two start buttons stack at full width where they would not fit side by side. */
  @media (max-width: 760px) {
    .start {
      flex-direction: column;
      align-items: stretch;
    }
  }
  .grow {
    flex: 1;
  }
</style>
