<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import type { Fill } from "#lib/rules/fill.ts";
  import { setNameError } from "#lib/rules/sets.ts";
  import FillPicker from "./FillPicker.svelte";
  import FormDialog from "./FormDialog.svelte";

  // Makes a rule set or edits one: its name, description and colour. `onSubmit` returns the server's refusal as text, or `null`
  // when it went through (the dialog then closes).
  let {
    open = $bindable(false),
    mode,
    initialName = "",
    initialDescription = "",
    initialFill = null,
    onSubmit,
  }: {
    open?: boolean;
    mode: "create" | "rename";
    initialName?: string;
    initialDescription?: string;
    /** The set's colour when editing; `null` for a new set, which Puddle then colours. */
    initialFill?: Fill | null;
    onSubmit: (
      name: string,
      description: string,
      fill: Fill | null,
    ) => Promise<string | null>;
  } = $props();

  const id = $props.id();
  let name = $state("");
  let description = $state("");
  let fill = $state<Fill | null>(null);
  let problem = $state<string | null>(null);
  let busy = $state(false);

  $effect(() => {
    if (open) {
      name = initialName;
      description = initialDescription;
      fill = initialFill;
      problem = null;
    }
  });

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    problem = setNameError(name);
    if (problem) return;
    busy = true;
    try {
      problem = await onSubmit(name.trim(), description.trim(), fill);
      if (problem === null) open = false;
    } finally {
      busy = false;
    }
  }
</script>

<FormDialog
  bind:open
  {busy}
  title={mode === "create" ? "New rule set" : "Edit rule set"}
  description={mode === "create"
    ? "A set starts empty and on for every workspace. Add entries to it here, or approve requests into it from the Inbox."
    : "The name and colour show on the Rules screen and in the Inbox."}
>
  <form onsubmit={submit} novalidate>
    <div class="field">
      <label for="{id}-name">Name</label>
      <input
        id="{id}-name"
        type="text"
        autocomplete="off"
        maxlength="64"
        bind:value={name}
        aria-invalid={problem ? "true" : undefined}
        aria-describedby={problem ? `${id}-error` : undefined}
      />
      {#if problem}
        <p class="error" id="{id}-error" role="alert">{problem}</p>
      {/if}
    </div>
    <div class="field">
      <label for="{id}-description">Description (optional)</label>
      <input
        id="{id}-description"
        type="text"
        autocomplete="off"
        maxlength="500"
        bind:value={description}
      />
    </div>
    <FillPicker bind:value={fill} {name} />
    <div class="actions">
      <button
        type="button"
        class="btn"
        disabled={busy}
        onclick={() => (open = false)}
      >
        Cancel
      </button>
      <button type="submit" class="btn primary" disabled={busy}>
        {mode === "create" ? "Make rule set" : "Save"}
      </button>
    </div>
  </form>
</FormDialog>
