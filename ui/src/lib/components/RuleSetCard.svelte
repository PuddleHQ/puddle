<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { patternLabel } from "#lib/rules/pattern.ts";
  import {
    globalState,
    isOn,
    type RuleSet,
    type EntryPage,
    type RuleSetEntry,
  } from "#lib/rules/sets.ts";
  import { workspaces as workspaceStore } from "#lib/stores/workspaces.svelte.ts";
  import HostName from "./HostName.svelte";
  import SetChip from "./SetChip.svelte";
  import ThreeWaySwitch from "./ThreeWaySwitch.svelte";
  import "#lib/theme/controls.css";

  // One rule set: what it is, its switch for every workspace and the workspaces that switch it
  // for themselves, and its entries. A set you made also has its own actions.
  let {
    set,
    workspaces,
    pending = false,
    onSwitch,
    onAddEntry,
    onRename,
    onDelete,
    onDeleteEntry,
    loadEntries,
  }: {
    set: RuleSet;
    /** Workspace ids a rule names, listed with the live ones for a per-workspace switch. */
    workspaces: string[];
    /** The switch for every workspace has a call out: it waits for the answer. */
    pending?: boolean;
    onSwitch: (
      set: RuleSet,
      workspace: string | null,
      enabled: boolean | null,
    ) => void;
    onAddEntry: (set: RuleSet) => void;
    onRename: (set: RuleSet) => void;
    onDelete: (set: RuleSet) => void;
    onDeleteEntry: (set: RuleSet, entry: RuleSetEntry) => void;
    /** Reads a page of a big built-in set's entries, optionally searched. */
    loadEntries: (
      set: RuleSet,
      query: string,
      offset: number,
    ) => Promise<EntryPage>;
  } = $props();

  const id = $props.id();
  const everywhere = $derived(isOn(set, null));
  const mine = $derived(set.kind === "user");
  // What switching the set on does, in words: a set is all allows, all denies or a mix.
  const effects = $derived(new Set(set.entries.map((entry) => entry.effect)));
  const does = $derived(
    effects.has("deny")
      ? effects.has("allow")
        ? "Allows and blocks"
        : "Blocks"
      : effects.has("allow")
        ? "Allows"
        : null,
  );
  // Every workspace there is, plus any a switch or a rule still names after it was deleted.
  const rows = $derived(
    [
      ...workspaceStore.list.map((w) => w.id as string),
      ...set.overrides.map((o) => o.workspace as string),
      ...workspaces,
    ]
      .filter((one, at, all) => all.indexOf(one) === at)
      .map((one) => ({
        id: one,
        label: workspaceStore.spokenLabelOf(one),
        own: set.overrides.find((o) => o.workspace === one)?.enabled ?? null,
      }))
      .sort((a, b) => a.label.localeCompare(b.label)),
  );

  // A big built-in set lists only its first entries; the rest is searched and paged in.
  const paged = $derived(set.entry_count > set.entries.length);
  let query = $state("");
  let listed = $state.raw<RuleSetEntry[] | null>(null);
  let matches = $state<number | null>(null);
  let loadProblem = $state<string | null>(null);
  const shown = $derived(listed ?? set.entries);
  const total = $derived(matches ?? set.entry_count);

  // The newest read wins: an older answer arriving late is dropped, and "Show more" waits for the
  // read that is out, so a page is never asked for or appended twice.
  let ticket = 0;
  let reading = $state(false);

  async function load(more: boolean) {
    if (more && reading) return;
    const call = ++ticket;
    loadProblem = null;
    const text = query.trim();
    if (!more && text === "") {
      reading = false;
      listed = null;
      matches = null;
      return;
    }
    reading = true;
    try {
      const page = await loadEntries(set, text, more ? shown.length : 0);
      if (call !== ticket) return;
      listed = more ? [...shown, ...page.entries] : page.entries;
      matches = page.total;
    } catch {
      if (call !== ticket) return;
      loadProblem = "Puddle couldn't read the entries.";
    } finally {
      if (call === ticket) reading = false;
    }
  }

  function changed(at: number): string {
    return new Intl.DateTimeFormat(undefined, { dateStyle: "medium" }).format(
      at,
    );
  }
</script>

<article class="set" aria-labelledby="{id}-name" data-set-id={set.id}>
  <header>
    <h3 id="{id}-name">
      <SetChip name={set.name} fill={set.fill} variant="chip" />
    </h3>
    {#if does !== null}<span class="meta wrap">{does}</span>{/if}
    {#if set.changed_at !== null}
      <span class="meta">Updated by Puddle {changed(set.changed_at)}</span>
    {/if}
  </header>
  {#if set.description !== ""}<p class="desc">{set.description}</p>{/if}

  <div class="row">
    <label class="switch">
      <input
        type="checkbox"
        role="switch"
        checked={everywhere}
        disabled={pending}
        onchange={(e) => {
          const next = e.currentTarget.checked;
          e.currentTarget.checked = everywhere;
          onSwitch(set, null, next);
        }}
      />
      On for every workspace
    </label>
    <span class="muted">{globalState(set)}</span>
    {#if set.global !== null}
      <button
        type="button"
        class="btn"
        onclick={() => onSwitch(set, null, null)}
      >
        Back to the default ({set.default_on ? "on" : "off"})
      </button>
    {/if}
  </div>

  <details class="per-workspace">
    <summary>
      Per workspace{set.overrides.length > 0
        ? ` (${set.overrides.length} differ${set.overrides.length === 1 ? "s" : ""})`
        : ""}
    </summary>
    {#if rows.length === 0}
      <p class="muted">There are no workspaces yet.</p>
    {:else}
      <ul class="overrides" aria-label="Switch {set.name} per workspace">
        {#each rows as row (row.id)}
          <li>
            <span class="ws">{row.label}</span>
            <ThreeWaySwitch
              label="{set.name} in {row.label}"
              value={row.own}
              inherited={everywhere}
              onChange={(next) => onSwitch(set, row.id, next)}
            />
          </li>
        {/each}
      </ul>
    {/if}
  </details>

  <details>
    <summary>
      {set.entry_count}
      {set.entry_count === 1 ? "entry" : "entries"}
    </summary>
    {#if paged}
      <form
        class="row"
        role="search"
        aria-label="Search the entries of {set.name}"
        onsubmit={(e) => {
          e.preventDefault();
          void load(false);
        }}
      >
        <div class="field">
          <label for="{id}-q">Search entries</label>
          <input
            id="{id}-q"
            type="search"
            autocomplete="off"
            spellcheck="false"
            bind:value={query}
          />
        </div>
        <button type="submit" class="btn">Search</button>
      </form>
    {/if}
    {#if shown.length === 0}
      <p class="muted">
        {matches !== null
          ? "No entry matches."
          : "No entries yet. Add one, or approve a request into this set from the Inbox."}
      </p>
    {:else}
      <ul class="entries">
        {#each shown as entry (entry.rule_id ?? entry.pattern)}
          <li>
            <span class="chip {entry.effect}">
              {entry.effect === "allow" ? "Allow" : "Deny"}
            </span>
            <HostName host={patternLabel(entry)} />
            {#if entry.note !== ""}<span class="muted">{entry.note}</span>{/if}
            {#if mine}
              <button
                type="button"
                class="btn"
                aria-label="Delete {patternLabel(entry)} from {set.name}"
                onclick={() => onDeleteEntry(set, entry)}
              >
                Delete
              </button>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if paged}
      <p class="muted" aria-live="polite">
        Showing {shown.length} of {total}{matches !== null ? " matches" : ""}.
      </p>
      {#if shown.length < total}
        <button
          type="button"
          class="btn"
          disabled={reading}
          onclick={() => void load(true)}
        >
          Show more
        </button>
      {/if}
      {#if loadProblem}<p class="error" role="alert">{loadProblem}</p>{/if}
    {/if}
  </details>

  {#if mine}
    <div class="row">
      <button type="button" class="btn" onclick={() => onAddEntry(set)}>
        Add entry
      </button>
      <button type="button" class="btn" onclick={() => onRename(set)}>
        Edit
      </button>
      <button type="button" class="btn deny" onclick={() => onDelete(set)}>
        Delete set
      </button>
    </div>
  {/if}
</article>

<style>
  .set {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-4);
    background: var(--color-surface);
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
  }
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  h3 {
    margin: 0;
    font-size: var(--text-md);
  }
  .desc,
  .muted {
    margin: 0;
    color: var(--color-text-muted);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--space-2);
  }
  .switch {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 1.75rem;
    font-weight: 600;
  }
  .field {
    display: grid;
    gap: var(--space-1);
  }
  .field label {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }
  .ws {
    min-width: 10rem;
    overflow-wrap: anywhere;
  }

  .overrides,
  .entries {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  /* At the largest text size a host label is wider than the line. The list scrolls in its own box
     rather than breaking inside a word or widening the card. */
  .entries {
    overflow-x: auto;
  }
  .overrides li,
  .entries li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    min-height: 1.75rem;
  }
  .entries li :global(.host) {
    white-space: nowrap;
    overflow-wrap: normal;
  }
  .mono {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
  }
  .error {
    margin: 0;
    color: var(--color-danger);
  }
  summary {
    cursor: pointer;
    min-height: 1.5rem;
  }
  .chip {
    display: inline-block;
    padding: 0 var(--space-2);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-pill);
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .chip.allow {
    color: var(--color-success);
    border-color: var(--color-success);
  }
  .chip.deny {
    color: var(--color-danger);
    border-color: var(--color-danger);
  }
</style>
