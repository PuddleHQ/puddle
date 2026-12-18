<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { Popover } from "bits-ui";
  import Info from "@lucide/svelte/icons/info";
  import type { Snippet } from "svelte";
  import "#lib/theme/controls.css";

  // The (i) beside a label: a rare edge case the reader asks for, never text that is always shown
  // (docs/ui-copy.md rule 1).
  let {
    about,
    children,
  }: {
    /** What the note is about, read as "About <about>". */
    about: string;
    children: Snippet;
  } = $props();
</script>

<Popover.Root>
  <Popover.Trigger
    class="info-tip-trigger"
    aria-label="About {about}"
    title="About {about}"
  >
    <Info aria-hidden="true" size={14} />
  </Popover.Trigger>
  <Popover.Portal>
    <Popover.Content
      class="info-tip"
      role="dialog"
      aria-label="About {about}"
      align="start"
      sideOffset={4}
    >
      {@render children()}
    </Popover.Content>
  </Popover.Portal>
</Popover.Root>

<style>
  :global(.info-tip-trigger) {
    display: inline-grid;
    place-items: center;
    min-width: 24px;
    min-height: 24px;
    padding: 0;
    margin: 0;
    vertical-align: middle;
    color: var(--color-text-muted);
    background: none;
    border: 0;
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  :global(.info-tip-trigger:hover) {
    color: var(--color-text);
  }
  :global(.info-tip) {
    z-index: 30;
    width: min(22rem, calc(100vw - 2 * var(--space-4)));
    padding: var(--space-3);
    font-size: var(--text-sm);
    background: var(--color-surface);
    color: var(--color-text);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
  }
  :global(.info-tip p) {
    margin: 0;
  }
</style>
