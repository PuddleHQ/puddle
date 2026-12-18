<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { AlertDialog } from "bits-ui";
  import { patternLabel } from "#lib/rules/pattern.ts";
  import { redundant, stayLine, type CoveredRule } from "#lib/rules/covers.ts";
  import type { Rule } from "#lib/rules/model.ts";
  import "#lib/theme/controls.css";

  // Asked right after a rule is saved, when it covers other rules of the same scope (R-72): the
  // ones that decide the same way can go in one step; the others stay and say why.
  let {
    open = $bindable(false),
    rule,
    title,
    covers,
    onRemove,
  }: {
    open?: boolean;
    /** The rule just saved. */
    rule: Pick<Rule, "pattern" | "pattern_kind"> | null;
    /** Replaces "<rule> covers N rules", for a question about several rules at once. */
    title?: string | undefined;
    covers: readonly CoveredRule[];
    /** Removes the rules; returns why it failed, or `null`. */
    onRemove: (ids: number[]) => Promise<string | null>;
  } = $props();

  let removeButton = $state<HTMLElement | null>(null);
  let working = $state(false);
  let error = $state<string | null>(null);

  const removable = $derived(redundant(covers));
  const staying = $derived(covers.filter((c) => c.cover !== "redundant"));
  const count = (n: number) => `${n} ${n === 1 ? "rule" : "rules"}`;

  async function remove() {
    working = true;
    error = null;
    try {
      error = await onRemove(removable.map((r) => r.id));
    } finally {
      working = false;
    }
    if (error === null) open = false;
  }
</script>

<AlertDialog.Root
  bind:open
  onOpenChange={(next) => {
    if (!next) error = null;
  }}
>
  <AlertDialog.Portal>
    <AlertDialog.Overlay class="confirm-overlay" />
    <AlertDialog.Content
      class="confirm-content"
      onEscapeKeydown={(event) => {
        if (working) event.preventDefault();
      }}
      onOpenAutoFocus={(event) => {
        // Removing rules that decide the same way changes no answer: the default.
        if (!removeButton) return;
        event.preventDefault();
        removeButton.focus();
      }}
    >
      <AlertDialog.Title class="confirm-title">
        {title ??
          `${rule ? patternLabel(rule) : ""} covers ${count(covers.length)}`}
      </AlertDialog.Title>
      <AlertDialog.Description class="confirm-body">
        {#if removable.length > 0}
          <span>
            {removable.length === 1 ? "This one decides" : "These decide"} the same
            way, so removing {removable.length === 1 ? "it" : "them"} changes no answer:
          </span>
          <ul class="covered">
            {#each removable as r (r.id)}
              <li class="mono">{patternLabel(r)}</li>
            {/each}
          </ul>
        {/if}
        {#if staying.length > 0}
          <span>Staying:</span>
          <ul class="covered">
            {#each staying as c (c.rule.id)}
              <li>{stayLine(c)}</li>
            {/each}
          </ul>
        {/if}
      </AlertDialog.Description>
      {#if error}<p class="confirm-error" role="alert">{error}</p>{/if}
      <div class="confirm-actions">
        <AlertDialog.Cancel class="btn" disabled={working}>
          {removable.length > 0 ? "Keep them" : "Close"}
        </AlertDialog.Cancel>
        {#if removable.length > 0}
          <AlertDialog.Action
            class="btn primary"
            disabled={working}
            bind:ref={removeButton}
            onclick={() => void remove()}
          >
            Remove {count(removable.length)}
          </AlertDialog.Action>
        {/if}
      </div>
    </AlertDialog.Content>
  </AlertDialog.Portal>
</AlertDialog.Root>

<style>
  .covered {
    margin: 0;
    padding-left: var(--space-4);
    display: grid;
    gap: var(--space-1);
  }
  .covered li {
    overflow-wrap: anywhere;
  }
</style>
