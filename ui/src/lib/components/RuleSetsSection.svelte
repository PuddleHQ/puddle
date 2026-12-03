<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { SvelteSet } from "svelte/reactivity";
  import LoadNotice from "./LoadNotice.svelte";
  import Plus from "@lucide/svelte/icons/plus";
  import type { Fill } from "#lib/rules/fill.ts";
  import {
    SETS_INTRO,
    type RuleSet,
    type RuleSetEntry,
  } from "#lib/rules/sets.ts";
  import {
    ruleSets as defaultStore,
    type RuleSetsStore,
  } from "#lib/stores/rule-sets.svelte.ts";
  import { toasts } from "#lib/stores/toasts.svelte.ts";
  import ConfirmDialog from "./ConfirmDialog.svelte";
  import RuleSetCard from "./RuleSetCard.svelte";
  import RuleSetDialog from "./RuleSetDialog.svelte";
  import "#lib/theme/controls.css";

  // The rule sets on the Rules screen: built-in ones and yours, their switches, and the dialogs
  // to make, rename and delete a set. Entries are rules: the page adds and deletes them.
  let {
    store = defaultStore,
    workspaces,
    onAddEntry,
    onDeleteEntry,
  }: {
    store?: RuleSetsStore;
    workspaces: string[];
    onAddEntry: (set: RuleSet) => void;
    onDeleteEntry: (set: RuleSet, entry: RuleSetEntry) => void;
  } = $props();

  const id = $props.id();
  let dialogOpen = $state(false);
  let dialogMode = $state<"create" | "rename">("create");
  let renaming = $state<RuleSet | null>(null);
  let switching = $state<{ set: RuleSet; enabled: boolean | null } | null>(
    null,
  );
  let switchOpen = $state(false);
  let deleting = $state<RuleSet | null>(null);
  let deleteOpen = $state(false);
  /** Sets whose switch for every workspace has a call out: that switch waits for the answer. */
  const savingEverywhere = new SvelteSet<string>();

  async function doSwitch(
    set: RuleSet,
    workspace: string | null,
    enabled: boolean | null,
  ) {
    if (workspace === null) savingEverywhere.add(set.id);
    const result = await store
      .switchSet(set.id, workspace, enabled)
      .finally(() => {
        if (workspace === null) savingEverywhere.delete(set.id);
      });
    if (!result.ok) {
      toasts.push(result.message, { tone: "error", ms: 8000 });
      return;
    }
    const where = workspace === null ? "every workspace" : workspace;
    const what =
      enabled === null
        ? `${set.name} follows the next level for ${where}`
        : `${set.name} is ${enabled ? "on" : "off"} for ${where}`;
    const closed =
      result.value > 0
        ? `; it decided ${result.value} waiting ${result.value === 1 ? "request" : "requests"}`
        : "";
    toasts.push(`${what}${closed}.`);
  }

  /** Turning a set on for every workspace asks first: it widens what every workspace reaches. */
  function onSwitch(
    set: RuleSet,
    workspace: string | null,
    enabled: boolean | null,
  ) {
    const widens =
      workspace === null &&
      (enabled === true || (enabled === null && set.default_on));
    if (widens) {
      switching = { set, enabled };
      switchOpen = true;
      return;
    }
    void doSwitch(set, workspace, enabled);
  }

  /** What turning the set on does to its entries: only deny entries block, only allow entries allow. */
  function verb(set: RuleSet) {
    const effects = new Set(set.entries.map((entry) => entry.effect));
    if (effects.has("deny")) return effects.has("allow") ? "apply" : "block";
    return "allow";
  }

  function confirmSwitch() {
    const pending = switching;
    switching = null;
    if (pending) void doSwitch(pending.set, null, pending.enabled);
  }

  async function submitDialog(
    name: string,
    description: string,
    fill: Fill | null,
  ) {
    const result =
      dialogMode === "create"
        ? await store.create(name, description, fill)
        : await store.rename(renaming?.id ?? "", name, description, fill);
    if (!result.ok) return result.message;
    toasts.push(
      dialogMode === "create"
        ? `Made rule set ${result.value.name}.`
        : `Saved rule set ${result.value.name}.`,
    );
    return null;
  }

  // Yours and the ones that ship with Puddle sit under their own sub-headings, so no set needs a
  // label that says which it is.
  const groups = $derived([
    { title: "Your sets", sets: store.sets.filter((s) => s.kind === "user") },
    {
      title: "Built-in sets",
      sets: store.sets.filter((s) => s.kind !== "user"),
    },
  ]);

  async function confirmDelete(set: RuleSet) {
    deleting = null;
    const result = await store.remove(set.id);
    toasts.push(
      result.ok ? `Deleted rule set ${set.name}.` : result.message,
      result.ok ? {} : { tone: "error", ms: 8000 },
    );
  }
</script>

<section aria-labelledby="{id}-title" class="sets">
  <div class="head">
    <div>
      <h2 id="{id}-title">Rule sets</h2>
      <p class="sub">{SETS_INTRO}</p>
    </div>
    <button
      type="button"
      class="btn"
      onclick={() => {
        dialogMode = "create";
        renaming = null;
        dialogOpen = true;
      }}
    >
      <Plus aria-hidden="true" size={16} />New rule set
    </button>
  </div>
  {#if store.status === "ready" && store.loadError}
    <LoadNotice what="the rule sets" message={store.loadError} stale />
  {/if}
  {#if store.status === "loading"}
    <p class="sub">Loading rule sets&hellip;</p>
  {:else if store.status === "failed"}
    <LoadNotice what="the rule sets" message={store.loadError} />
  {:else}
    {#each groups as group (group.title)}
      {#if group.sets.length > 0}
        <h3>{group.title}</h3>
        {#each group.sets as set (set.id)}
          <RuleSetCard
            {set}
            {workspaces}
            pending={savingEverywhere.has(set.id)}
            {onSwitch}
            {onAddEntry}
            {onDeleteEntry}
            loadEntries={async (s, q, offset) => {
              const page = await store.entries(s.id, q, offset);
              if (!page.ok) throw new Error(page.message);
              return page.value;
            }}
            onRename={(s) => {
              dialogMode = "rename";
              renaming = s;
              dialogOpen = true;
            }}
            onDelete={(s) => {
              deleting = s;
              deleteOpen = true;
            }}
          />
        {/each}
      {/if}
    {/each}
  {/if}
</section>

<RuleSetDialog
  bind:open={dialogOpen}
  mode={dialogMode}
  initialName={renaming?.name ?? ""}
  initialDescription={renaming?.description ?? ""}
  initialFill={dialogMode === "rename" ? (renaming?.fill ?? null) : null}
  onSubmit={submitDialog}
/>
<ConfirmDialog
  bind:open={switchOpen}
  title="Turn on for every workspace?"
  summary={switching
    ? `${switching.set.name}: ${verb(switching.set)} its ${switching.set.entries.length} ${switching.set.entries.length === 1 ? "entry" : "entries"} in every workspace`
    : ""}
  detail="This covers every workspace you have now and any you create later, except those you switch off. Your own rules still decide first."
  confirmLabel="Turn on everywhere"
  onConfirm={confirmSwitch}
  onCancel={() => {
    switching = null;
  }}
/>
<ConfirmDialog
  bind:open={deleteOpen}
  title="Delete this rule set?"
  summary={deleting
    ? `${deleting.name} and its ${deleting.entries.length} ${deleting.entries.length === 1 ? "entry" : "entries"}`
    : ""}
  detail="Requests its entries allowed or denied are decided anew the next time a workspace asks. Connections that are already open stay open."
  confirmLabel="Delete rule set"
  tone="deny"
  onConfirm={() => {
    if (deleting) void confirmDelete(deleting);
  }}
  onCancel={() => {
    deleting = null;
  }}
/>

<style>
  .sets {
    display: grid;
    gap: var(--space-3);
    margin-top: var(--space-6);
  }
  .head {
    display: flex;
    /* The button drops below the words when the line is too narrow; squeezed beside them it shrinks
       under its label, which spills out of the box and widens the page. */
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--space-4);
  }
  .head > :first-child {
    flex: 1 1 20rem;
    min-width: 0;
  }
  h3 {
    margin: var(--space-3) 0 0;
    font-size: var(--text-md);
    color: var(--color-text-muted);
  }
  h2 {
    margin: 0;
    font-size: var(--text-lg);
  }
  .sub {
    margin: var(--space-1) 0 0;
    color: var(--color-text-muted);
    max-width: 52rem;
  }
</style>
