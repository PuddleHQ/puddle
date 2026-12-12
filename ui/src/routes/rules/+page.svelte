<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { patternLabel } from "#lib/rules/pattern.ts";
  import LoadNotice from "#lib/components/LoadNotice.svelte";
  import RuleCheckCard from "#lib/components/RuleCheckCard.svelte";
  import { onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { settleFocus } from "#lib/focus.ts";
  import Plus from "@lucide/svelte/icons/plus";
  import AddRuleDialog from "#lib/components/AddRuleDialog.svelte";
  import ConfirmDialog from "#lib/components/ConfirmDialog.svelte";
  import CoveredRulesDialog from "#lib/components/CoveredRulesDialog.svelte";
  import ExpiryDialog from "#lib/components/ExpiryDialog.svelte";
  import RequestRulesSection from "#lib/components/RequestRulesSection.svelte";
  import RuleSetsSection from "#lib/components/RuleSetsSection.svelte";
  import RuleTable from "#lib/components/RuleTable.svelte";
  import SystemManagedList from "#lib/components/SystemManagedList.svelte";
  import Toast from "#lib/components/Toast.svelte";
  import WorkspaceSelect from "#lib/components/WorkspaceSelect.svelte";
  import {
    DEFAULT_SORT,
    NO_FILTER,
    isOwn,
    PRECEDENCE,
    ruleName,
    view,
    workspacesIn,
    type Filter,
    type Rule,
    type Sort,
    type SortKey,
  } from "#lib/rules/model.ts";
  import {
    rulesStore as store,
    type NewRule,
    type ServerError,
  } from "#lib/stores/rules.svelte.ts";
  import { toasts } from "#lib/stores/toasts.svelte.ts";
  import { worthAsking, type CoveredRule } from "#lib/rules/covers.ts";
  import {
    isOn,
    userSetNumber,
    type RuleSet,
    type RuleSetEntry,
  } from "#lib/rules/sets.ts";
  import { ruleSets } from "#lib/stores/rule-sets.svelte.ts";
  import { workspaces as workspaceList } from "#lib/stores/workspaces.svelte.ts";
  import "#lib/theme/controls.css";

  const SCOPE_FILTER = [
    { value: "any", label: "Any" },
    { value: "global", label: "Every workspace" },
  ] as const;

  let now = $state(Date.now());
  let filter = $state<Filter>({ ...NO_FILTER });
  let sort = $state<Sort>({ ...DEFAULT_SORT });
  let heading = $state<HTMLElement>();
  let addOpen = $state(false);
  let addError = $state<ServerError | null>(null);
  let addDialog = $state<{
    clear: () => void;
    intoSet: (set: number) => void;
    prefill: (host: string, workspaceId: string | null) => void;
    edit: (rule: Rule) => void;
  }>();
  let draft = $state<NewRule | null>(null);
  // The rule the open form edits, and the one a confirm step holds an edit of.
  let editing = $state<Rule | null>(null);
  let draftEditing = $state<Rule | null>(null);
  let confirmGlobalOpen = $state(false);
  let confirmProviderOpen = $state(false);
  let expiryRule = $state<Rule | null>(null);
  let expiryOpen = $state(false);
  let deleting = $state<Rule | null>(null);
  let deleteOpen = $state(false);
  let deletingEntry = $state<{ set: RuleSet; entry: RuleSetEntry } | null>(
    null,
  );
  let deleteEntryOpen = $state(false);
  // The rule just saved and the rules it covers, while the dialog asks about them.
  let covering = $state<Rule | null>(null);
  let covered = $state.raw<CoveredRule[]>([]);
  let coveredOpen = $state(false);

  const own = $derived(store.rules.filter(isOwn));
  const shown = $derived(view(own, filter, sort, now));
  const workspaces = $derived(workspacesIn(store.rules));
  const setChoices = $derived(
    ruleSets.sets
      .filter((s) => s.kind === "user")
      .map((s) => ({
        id: userSetNumber(s) ?? 0,
        name: s.name,
        fill: s.fill,
        everywhere: isOn(s, null),
      })),
  );
  const filtered = $derived(
    filter.host.trim() !== "" ||
      filter.scope !== "any" ||
      filter.effect !== "any" ||
      filter.state !== "any",
  );

  /** The rule on method and path an Activity link named (`?request-rule=<id>`). */
  let selectedRequestRule = $state<number | undefined>(undefined);

  onMount(() => {
    const named = new URLSearchParams(window.location.search).get(
      "request-rule",
    );
    if (named !== null && /^\d+$/.test(named)) {
      selectedRequestRule = Number(named);
    }
    const query = new URLSearchParams(window.location.search);
    const newHost = query.get("new-rule");
    if (newHost !== null && newHost !== "") {
      addDialog?.prefill(newHost, query.get("workspace"));
      addOpen = true;
    }
    const stop = store.start();
    const stopSets = ruleSets.start();
    // The dropdowns and the names in the table read the live workspace list.
    const stopWorkspaces = workspaceList.start();
    const clock = setInterval(() => {
      now = Date.now();
    }, 30_000);
    return () => {
      stop();
      stopSets();
      stopWorkspaces();
      clearInterval(clock);
    };
  });

  function sortBy(key: SortKey) {
    sort =
      sort.key === key
        ? { key, direction: sort.direction === "asc" ? "desc" : "asc" }
        : {
            key,
            direction: key === "created" || key === "expires" ? "desc" : "asc",
          };
  }

  /** Every workspace, or a set that is on for every workspace: asks first. */
  function widensScope(scope: NewRule["scope"]): boolean {
    if (scope.type === "global") return true;
    if (scope.type !== "set") return false;
    return setChoices.some((s) => s.id === scope.set && s.everywhere);
  }

  /** A new rule asks when it reaches every workspace; an edit only when it newly does. */
  function widens(rule: NewRule): boolean {
    return (
      widensScope(rule.scope) &&
      (editing === null || !widensScope(editing.scope))
    );
  }

  /** "every workspace", or "rule set Client X". */
  function draftWhere(rule: NewRule): string {
    const scope = rule.scope;
    if (scope.type === "workspace") return `in workspace ${scope.workspace}`;
    if (scope.type !== "set") return "for every workspace";
    const name = setChoices.find((s) => s.id === scope.set)?.name ?? "?";
    return `in rule set ${name}, which is on for every workspace`;
  }

  function addEntry(set: RuleSet) {
    const number = userSetNumber(set);
    if (number === null) return;
    editing = null;
    addDialog?.intoSet(number);
    addOpen = true;
  }

  function askDeleteEntry(set: RuleSet, entry: RuleSetEntry) {
    if (entry.rule_id === null) return;
    deletingEntry = { set, entry };
    deleteEntryOpen = true;
  }

  async function confirmDeleteEntry() {
    const held = deletingEntry;
    deletingEntry = null;
    const ruleId = held?.entry.rule_id;
    if (!held || ruleId === null || ruleId === undefined) return;
    const { set, entry } = held;
    const result = await store.remove(ruleId);
    await ruleSets.refresh();
    toasts.push(
      result.ok
        ? `Deleted ${patternLabel(entry)} from ${set.name}.`
        : result.message,
      result.ok ? {} : { tone: "error", ms: 8000 },
    );
  }

  /** The form's answer: asks first when the rule reaches further, then adds or saves it. */
  async function create(rule: NewRule): Promise<ServerError | null> {
    if (widens(rule)) {
      draft = rule;
      draftEditing = editing;
      addOpen = false;
      confirmGlobalOpen = true;
      return null;
    }
    const refusal = editing
      ? await finishEdit(editing, rule)
      : await finishAdd(rule);
    if (refusal?.field === "confirm") {
      // A provider's shared suffix: say what it covers and let the user confirm it.
      draft = rule;
      draftEditing = editing;
      addOpen = false;
      confirmProviderOpen = true;
      return null;
    }
    return refusal;
  }

  function editRule(rule: Rule) {
    editing = rule;
    addError = null;
    addDialog?.edit(rule);
  }

  async function finishEdit(
    rule: Rule,
    edit: NewRule,
  ): Promise<ServerError | null> {
    const result = await store.update(rule.id, {
      ...edit,
      expires_at: edit.expires_at ?? null,
    });
    if (!result.ok) return { field: result.field, message: result.message };
    addOpen = false;
    editing = null;
    addDialog?.clear();
    // The rule may have left or entered a set.
    if (rule.scope.type === "set" || result.rule.scope.type === "set") {
      await ruleSets.refresh();
    }
    toasts.push(`Saved: ${ruleName(result.rule)}.`);
    await askAboutCovered(result.rule);
    return null;
  }

  async function finishAdd(rule: NewRule): Promise<ServerError | null> {
    const result = await store.add(rule);
    if (!result.ok) return { field: result.field, message: result.message };
    addOpen = false;
    addDialog?.clear();
    if (result.rule.scope.type === "set") await ruleSets.refresh();
    toasts.push(`Added: ${ruleName(result.rule)}.`);
    await askAboutCovered(result.rule);
    return null;
  }

  /** After a save: offers to remove the rules the saved rule makes redundant (R-72). */
  async function askAboutCovered(rule: Rule) {
    const found = await store.covers(rule.id);
    if (found === null || !worthAsking(found)) return;
    covering = rule;
    covered = found;
    coveredOpen = true;
  }

  async function removeCovered(ids: number[]): Promise<string | null> {
    const rule = covering;
    if (!rule) return null;
    const result = await store.absorb(rule.id, ids);
    if (!result.ok) return result.message;
    if (rule.scope.type === "set") await ruleSets.refresh();
    toasts.push(
      `Removed ${ids.length} ${ids.length === 1 ? "rule" : "rules"} covered by ${patternLabel(rule)}.`,
    );
    return null;
  }

  async function confirmGlobal() {
    const rule = draft;
    const edited = draftEditing;
    draft = null;
    draftEditing = null;
    if (!rule) return;
    const refusal = edited
      ? await finishEdit(edited, rule)
      : await finishAdd(rule);
    if (refusal) {
      addError = refusal;
      addOpen = true;
    }
  }

  async function confirmProvider() {
    const rule = draft;
    const edited = draftEditing;
    draft = null;
    draftEditing = null;
    if (!rule) return;
    const confirmed = { ...rule, confirm_provider_suffix: true };
    const refusal = edited
      ? await finishEdit(edited, confirmed)
      : await finishAdd(confirmed);
    if (refusal) {
      addError = refusal;
      addOpen = true;
    }
  }

  function cancelGlobal() {
    draft = null;
    draftEditing = null;
    addOpen = true;
  }

  function changeExpiry(rule: Rule) {
    expiryRule = rule;
    expiryOpen = true;
  }

  async function saveExpiry(rule: Rule, expiresAt: number | null) {
    const result = await store.setExpiry(rule.id, expiresAt);
    if (!result.ok) return result.message;
    toasts.push(
      expiresAt === null
        ? `${patternLabel(rule)} never expires now.`
        : `Changed the expiry of ${patternLabel(rule)}.`,
    );
    return null;
  }

  // Rules whose switch call is out: the switch waits for the answer.
  const switching = new SvelteSet<number>();

  async function switchRule(rule: Rule, enabled: boolean) {
    switching.add(rule.id);
    const result = await store.setEnabled(rule.id, enabled);
    switching.delete(rule.id);
    toasts.push(
      result.ok
        ? `${patternLabel(rule)} is ${enabled ? "on" : "off"}.`
        : result.message,
      result.ok ? {} : { tone: "error", ms: 8000 },
    );
  }

  function askDelete(rule: Rule) {
    deleting = rule;
    deleteOpen = true;
  }

  async function confirmDelete() {
    const rule = deleting;
    deleting = null;
    if (!rule) return;
    const index = shown.findIndex((r) => r.id === rule.id);
    const neighbours = [shown[index + 1], shown[index - 1]]
      .filter((r): r is Rule => r !== undefined)
      .map((r) => r.id);
    const result = await store.remove(rule.id);
    toasts.push(
      result.ok ? `Deleted: ${ruleName(rule)}.` : result.message,
      result.ok ? {} : { tone: "error", ms: 8000 },
    );
    await settleFocus(
      neighbours.map((id) => `[data-rule-id="${id}"] button`),
      heading,
    );
  }

  const deleteSummary = $derived(deleting ? ruleName(deleting) : "");
</script>

<div class="head">
  <div>
    <h1 tabindex="-1" bind:this={heading}>Rules</h1>
    <p class="sub">
      What each workspace may reach. Anything without a rule waits in the Inbox.
    </p>
    <p class="sub" id="precedence">{PRECEDENCE}</p>
  </div>
  <button
    type="button"
    class="btn primary"
    onclick={() => {
      editing = null;
      addDialog?.clear();
      addOpen = true;
    }}
  >
    <Plus aria-hidden="true" size={16} />Add rule
  </button>
</div>

{#if store.status === "ready" && store.loadError}
  <LoadNotice what="the rules" message={store.loadError} stale />
{/if}

<RuleCheckCard />

{#if store.status === "loading"}
  <p class="muted">Loading rules&hellip;</p>
{:else if store.status === "failed"}
  <LoadNotice what="the rules" message={store.loadError} />
{:else}
  {#if own.length > 0}
    <form
      class="filters"
      role="search"
      aria-label="Filter rules"
      onsubmit={(e) => e.preventDefault()}
    >
      <div class="field">
        <label for="f-host">Host contains</label>
        <input
          id="f-host"
          type="search"
          autocomplete="off"
          placeholder="for example github.com"
          bind:value={filter.host}
        />
      </div>
      <div class="field">
        <label for="f-scope">Workspace</label>
        <WorkspaceSelect
          id="f-scope"
          bind:value={filter.scope}
          known={workspaces}
          leading={SCOPE_FILTER}
        />
      </div>
      <div class="field">
        <label for="f-effect">Effect</label>
        <select id="f-effect" bind:value={filter.effect}>
          <option value="any">Any</option>
          <option value="allow">Allow</option>
          <option value="deny">Deny</option>
        </select>
      </div>
      <div class="field">
        <label for="f-state">State</label>
        <select id="f-state" bind:value={filter.state}>
          <option value="any">Any</option>
          <option value="active">Active</option>
          <option value="expired">Expired</option>
        </select>
      </div>
      {#if filtered}
        <button
          type="button"
          class="btn"
          onclick={() => (filter = { ...NO_FILTER })}
        >
          Clear filters
        </button>
      {/if}
    </form>
    <p class="count" aria-live="polite">
      {shown.length === own.length
        ? `${own.length} ${own.length === 1 ? "rule" : "rules"}`
        : `${shown.length} of ${own.length} rules`}
    </p>
  {/if}

  {#if own.length === 0}
    <section class="empty">
      <h2>No rules yet</h2>
      <p>
        Nothing is allowed or denied in advance. Requests wait in the
        <a href="/inbox">Inbox</a> until you decide, or add a rule here.
      </p>
    </section>
  {:else if shown.length === 0}
    <section class="empty">
      <h2>No rule matches</h2>
      <p>Change the filters to see more.</p>
    </section>
  {:else}
    <RuleTable
      rules={shown}
      {sort}
      {now}
      onSort={sortBy}
      onEdit={editRule}
      onExpiry={changeExpiry}
      onDelete={askDelete}
      pending={switching}
      onEnabled={(rule, enabled) => void switchRule(rule, enabled)}
    />
  {/if}
{/if}

<RequestRulesSection {workspaces} {now} selected={selectedRequestRule} />

<RuleSetsSection
  store={ruleSets}
  {workspaces}
  onAddEntry={addEntry}
  onDeleteEntry={askDeleteEntry}
/>
<SystemManagedList hosts={ruleSets.system} />

<AddRuleDialog
  bind:this={addDialog}
  bind:open={addOpen}
  bind:error={addError}
  {workspaces}
  sets={setChoices}
  now={() => Date.now()}
  onSubmit={create}
/>
<ExpiryDialog
  bind:open={expiryOpen}
  rule={expiryRule}
  now={() => Date.now()}
  onSave={saveExpiry}
/>
<ConfirmDialog
  bind:open={deleteOpen}
  title="Delete this rule?"
  summary={deleteSummary}
  detail="Requests it allowed or denied are decided anew the next time a workspace asks. Connections that are already open stay open."
  confirmLabel="Delete rule"
  tone="deny"
  onConfirm={() => void confirmDelete()}
  onCancel={() => {
    deleting = null;
  }}
/>
<ConfirmDialog
  bind:open={deleteEntryOpen}
  title="Delete this rule?"
  summary={deletingEntry
    ? `${patternLabel(deletingEntry.entry)} in ${deletingEntry.set.name}`
    : ""}
  detail="Requests it allowed or denied are decided anew the next time a workspace asks. Connections that are already open stay open."
  confirmLabel="Delete rule"
  tone="deny"
  onConfirm={() => void confirmDeleteEntry()}
  onCancel={() => {
    deletingEntry = null;
  }}
/>
<ConfirmDialog
  bind:open={confirmGlobalOpen}
  title={draft?.effect === "deny"
    ? "Deny for every workspace?"
    : "Allow for every workspace?"}
  summary={draft
    ? `${draft.effect === "deny" ? "Deny" : "Allow"} ${draft.pattern} ${draftWhere(draft)}`
    : ""}
  detail="This covers every workspace you have now and any you create later. You can delete the rule here."
  confirmLabel={draft?.effect === "deny"
    ? "Deny in every workspace"
    : "Allow in every workspace"}
  tone={draft?.effect === "deny" ? "deny" : "allow"}
  onConfirm={() => void confirmGlobal()}
  onCancel={cancelGlobal}
/>
<ConfirmDialog
  bind:open={confirmProviderOpen}
  title="Cover every account of this provider?"
  summary={draft
    ? `${draft.effect === "deny" ? "Deny" : "Allow"} ${draft.pattern} ${draftWhere(draft)}`
    : ""}
  detail="This name is shared by the provider's customers: the rule also covers other people's accounts, not only yours. Allowing it lets this workspace reach any of them. A narrower rule such as an account of your own (for example myaccount.blob.core.windows.net) is safer."
  confirmLabel={draft?.effect === "deny"
    ? "Deny every account"
    : "Allow every account"}
  tone={draft?.effect === "deny" ? "deny" : "allow"}
  onConfirm={() => void confirmProvider()}
  onCancel={cancelGlobal}
/>
<CoveredRulesDialog
  bind:open={coveredOpen}
  rule={covering}
  covers={covered}
  onRemove={removeCovered}
/>
<Toast />

<style>
  .head {
    display: flex;
    /* The button drops below the words when the line is too narrow; squeezed beside them it shrinks
       under its label, which spills out of the box and widens the page. */
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--space-4);
    margin-bottom: var(--space-4);
  }
  .head > :first-child {
    flex: 1 1 20rem;
    min-width: 0;
  }
  .sub,
  .muted,
  .count {
    margin: var(--space-1) 0 0;
    color: var(--color-text-muted);
  }
  .sub {
    max-width: var(--page-reading-width);
  }
  .filters {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--space-3);
    margin-bottom: var(--space-2);
  }
  .field {
    display: grid;
    gap: var(--space-1);
  }
  .field label {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }

  .count {
    margin-bottom: var(--space-2);
    font-size: var(--text-sm);
  }
  /* An empty screen is plain words on the page, not a box. */
  .empty {
    padding-block: var(--space-4);
  }
  .empty h2,
  .empty p {
    margin: 0 0 var(--space-2);
  }
</style>
