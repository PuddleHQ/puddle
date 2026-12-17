<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import ConfirmDialog from "#lib/components/ConfirmDialog.svelte";
  import { takeRecommendedMode } from "#lib/stores/interception.svelte.ts";
  import { finishFlow } from "#lib/welcome/finish.ts";
  import StepHeading from "#lib/welcome/StepHeading.svelte";
  import { around, WELCOME_ROOT } from "#lib/welcome/steps.ts";
  import "#lib/theme/controls.css";

  let leaving = $state(false);
  let asking = $state(false);

  /** Ends the flow here: it is not shown again. The check and the settings stay reachable. */
  async function skip() {
    leaving = true;
    await takeRecommendedMode();
    await finishFlow();
  }
</script>

<StepHeading title="Welcome to Puddle" />
<div class="actions">
  <button
    type="button"
    class="btn"
    disabled={leaving}
    onclick={() => (asking = true)}
  >
    Skip setup
  </button>
  <a class="btn primary" href={around("welcome").next}>Continue</a>
</div>
<ConfirmDialog
  bind:open={asking}
  title="Skip setup?"
  summary="Puddle takes its recommended setting for reading HTTPS traffic."
  confirmLabel="Skip setup"
  onConfirm={() => void skip()}
/>
<p class="import">
  <a class="btn" href={`${WELCOME_ROOT}/import`}>Import a backup</a>
</p>

<style>
  .import {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--color-text-muted);
    text-align: right;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
