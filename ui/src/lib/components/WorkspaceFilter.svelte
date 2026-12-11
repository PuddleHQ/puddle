<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  /** One chip per workspace with waiting requests, named by its display name, with its count. */
  export interface FilterOption {
    id: string;
    label: string;
    count: number;
  }
  interface Props {
    options: readonly FilterOption[];
    total: number;
    selected: string | null;
    onSelect: (workspace: string | null) => void;
  }
  const { options, total, selected, onSelect }: Props = $props();
</script>

<div
  class="filter"
  role="group"
  aria-label="Show requests from"
  data-testid="workspace-filter"
>
  <button
    type="button"
    class="chipbtn"
    aria-pressed={selected === null}
    onclick={() => onSelect(null)}
  >
    All workspaces <span class="count">{total}</span>
  </button>
  {#each options as option (option.id)}
    <button
      type="button"
      class="chipbtn"
      aria-pressed={selected === option.id}
      onclick={() => onSelect(option.id)}
    >
      <span class="name">{option.label}</span>
      <span class="count">{option.count}</span>
    </button>
  {/each}
</div>

<style>
  .filter {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-bottom: var(--space-4);
  }
  .chipbtn {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    padding: 0 var(--space-3);
    min-height: 28px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-pill);
    background: var(--color-surface);
    color: var(--color-text);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .chipbtn[aria-pressed="true"] {
    border-color: var(--color-accent);
    background: var(--color-surface-raised);
    font-weight: 600;
  }
  .name {
    overflow-wrap: anywhere;
  }
  .count {
    color: var(--color-text-muted);
  }
</style>
