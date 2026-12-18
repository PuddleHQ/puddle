<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  // One choice from the workspace colours, or none. Each swatch carries its name as text, so the
  // colour is never the only sign of the choice.
  import {
    ACCENT_COLOURS,
    accentLabel,
    accentStyle,
    type AccentColour,
  } from "#lib/theme/workspace-colours.ts";

  let {
    value,
    label = "Colour",
    disabled = false,
    onchange,
  }: {
    value: AccentColour | null;
    label?: string;
    disabled?: boolean;
    onchange: (colour: AccentColour | null) => void;
  } = $props();

  const name = `accent-${Math.random().toString(36).slice(2, 8)}`;
</script>

<div class="picker" role="radiogroup" aria-label={label}>
  <label class="choice">
    <input
      type="radio"
      {name}
      checked={value === null}
      {disabled}
      onchange={() => onchange(null)}
    />
    <span class="swatch none" aria-hidden="true"></span>None
  </label>
  {#each ACCENT_COLOURS as colour (colour)}
    <label class="choice" style={accentStyle(colour)}>
      <input
        type="radio"
        {name}
        checked={value === colour}
        {disabled}
        onchange={() => onchange(colour)}
      />
      <span class="swatch" aria-hidden="true"></span>{accentLabel(colour)}
    </label>
  {/each}
</div>

<style>
  .picker {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-4);
  }
  .choice {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--target-min);
  }
  .swatch {
    width: 1rem;
    height: 1rem;
    border-radius: var(--radius-pill);
    background: var(--ws-accent);
    border: 1px solid var(--color-border);
  }
  .swatch.none {
    background: transparent;
  }
</style>
