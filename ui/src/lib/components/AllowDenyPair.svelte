<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import Check from "@lucide/svelte/icons/check";
  import X from "@lucide/svelte/icons/x";
  import "#lib/theme/controls.css";

  // Allow and Deny, always as this pair: Allow first, Deny second, the same size, side by side.
  // `filled` is for the one decision on screen; lists draw them outlined.
  let {
    onAllow,
    onDeny,
    allowLabel = "Allow",
    denyLabel = "Deny",
    allowAria,
    denyAria,
    denyOnly = false,
    filled = false,
    icons = false,
    onMenu,
    menuOpen = null,
    menuHost = "",
  }: {
    onAllow: (event: MouseEvent) => void;
    onDeny: (event: MouseEvent) => void;
    allowLabel?: string;
    denyLabel?: string;
    allowAria?: string;
    denyAria?: string;
    /** The destination can't be approved yet; only Deny is offered. */
    denyOnly?: boolean;
    filled?: boolean;
    icons?: boolean;
    /** Gives each button a caret that opens its duration menu (split button); the element is where the menu hangs from. */
    onMenu?: (effect: "allow" | "deny", anchor: HTMLElement) => void;
    /** Which caret's menu is open, for `aria-expanded`. */
    menuOpen?: "allow" | "deny" | null;
    menuHost?: string;
  } = $props();
</script>

{#snippet caret(effect: "allow" | "deny")}
  {#if onMenu}
    <button
      type="button"
      class="btn caret {effect}"
      data-caret={effect}
      aria-label="How long to {effect} {menuHost}"
      aria-haspopup="menu"
      aria-expanded={menuOpen === effect}
      onclick={(event) => onMenu(effect, event.currentTarget)}
    ></button>
  {/if}
{/snippet}

<span class="pair" class:filled>
  {#if !denyOnly}
    <span class="split">
      <button
        type="button"
        class="btn allow"
        aria-label={allowAria}
        onclick={onAllow}
      >
        {#if icons}<Check aria-hidden="true" size={16} />{/if}{allowLabel}
      </button>{@render caret("allow")}
    </span>
  {/if}
  <span class="split">
    <button
      type="button"
      class="btn deny"
      aria-label={denyAria}
      onclick={onDeny}
    >
      {#if icons}<X aria-hidden="true" size={16} />{/if}{denyLabel}
    </button>{@render caret("deny")}
  </span>
</span>

<style>
  .pair {
    display: inline-flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .split {
    display: inline-flex;
  }
  .split > .btn:first-child {
    min-width: 4.5rem;
  }
  /* The caret joins its button: one edge, no gap, rounded only at the outer corners. */
  .split > .btn:first-child:not(:last-child) {
    border-start-end-radius: 0;
    border-end-end-radius: 0;
  }
  .caret {
    padding-inline: var(--space-2);
    margin-inline-start: -1px;
    border-start-start-radius: 0;
    border-end-start-radius: 0;
  }
  /* Drawn here, not as an icon element: an inbox of 500 rows draws 1000 of them. */
  .caret::after {
    content: "";
    width: 0.4rem;
    height: 0.4rem;
    border-right: 2px solid currentColor;
    border-bottom: 2px solid currentColor;
    transform: translateY(-25%) rotate(45deg);
  }
  .filled .btn.allow {
    background: var(--color-success);
    color: var(--color-surface);
  }
  .filled .btn.deny {
    background: var(--color-danger);
    color: var(--color-surface);
  }
</style>
