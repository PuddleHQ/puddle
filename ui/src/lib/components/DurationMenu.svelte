<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { DropdownMenu } from "bits-ui";
  import {
    QUICK_DURATIONS,
    type DurationSecs,
    type Effect,
  } from "#lib/decision/model.ts";
  import "#lib/theme/controls.css";

  // The menu behind the caret of Allow or Deny: how long. One instance serves the whole list,
  // anchored to the caret it was opened from. A choice decides at once for this workspace and
  // this exact host; scope and subdomains stay with the more-choices arrow.
  let {
    open = $bindable(false),
    effect,
    host,
    anchor,
    onPick,
    onClose,
  }: {
    open?: boolean;
    effect: Effect;
    host: string;
    /** The caret it hangs from, and gives focus back to. */
    anchor: HTMLElement | null;
    onPick: (secs: DurationSecs) => void;
    onClose: () => void;
  } = $props();

  const verb = $derived(effect === "allow" ? "Allow" : "Deny");
</script>

<DropdownMenu.Root
  bind:open
  onOpenChange={(next) => {
    if (!next) onClose();
  }}
>
  <DropdownMenu.Portal>
    <DropdownMenu.Content
      class="row-menu duration-menu"
      align="end"
      sideOffset={4}
      customAnchor={anchor}
      aria-label="How long to {verb.toLowerCase()} {host}"
      onCloseAutoFocus={(event) => {
        event.preventDefault();
        if (anchor?.isConnected) anchor.focus();
      }}
    >
      {#each QUICK_DURATIONS as option (option.secs)}
        <DropdownMenu.Item
          class="row-menu-item"
          onSelect={() => onPick(option.secs)}
        >
          {verb}
          {option.secs === null ? "permanently" : option.phrase}
        </DropdownMenu.Item>
      {/each}
    </DropdownMenu.Content>
  </DropdownMenu.Portal>
</DropdownMenu.Root>
