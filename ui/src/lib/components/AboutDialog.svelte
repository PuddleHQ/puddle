<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import FormDialog from "./FormDialog.svelte";
  import { about, UNKNOWN } from "#lib/stores/about.svelte.ts";
  import { REPOSITORY_URL } from "#lib/nav.ts";

  let { open = $bindable(false) }: { open?: boolean } = $props();

  let copied = $state(false);
  const version = $derived(about.shown ?? UNKNOWN);
  const commit = $derived(about.commit ?? UNKNOWN);

  async function copy() {
    try {
      await navigator.clipboard.writeText(
        `Puddle ${version} (commit ${commit})`,
      );
      copied = true;
    } catch {
      copied = false;
    }
  }
</script>

<FormDialog
  bind:open
  title="About Puddle"
  onClose={() => {
    copied = false;
  }}
>
  <p class="made">Puddle is made by Tijs van Kampen.</p>
  <dl class="facts">
    <dt>Source</dt>
    <dd><a href={REPOSITORY_URL} rel="noreferrer">{REPOSITORY_URL}</a></dd>
    <dt>Version</dt>
    <dd data-testid="about-version">{version}</dd>
    <dt>Commit</dt>
    <dd><code data-testid="about-commit">{commit}</code></dd>
  </dl>
  <div class="actions">
    <button type="button" class="btn" onclick={() => void copy()}>
      {copied ? "Copied" : "Copy version and commit"}
    </button>
    <button type="button" class="btn" onclick={() => (open = false)}>
      Close
    </button>
  </div>
</FormDialog>

<style>
  .made {
    margin: 0;
  }
  .facts {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--space-2) var(--space-4);
    margin: 0;
  }
  dt {
    color: var(--color-text-muted);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    justify-content: flex-end;
  }
</style>
