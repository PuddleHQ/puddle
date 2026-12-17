<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { tick } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import ConfirmDialog from "./ConfirmDialog.svelte";
  import CoveredRulesDialog from "./CoveredRulesDialog.svelte";
  import DurationMenu from "./DurationMenu.svelte";
  import OptionsPopover from "./OptionsPopover.svelte";
  import { patternLabel } from "#lib/rules/pattern.ts";
  import { decidedSentence, type Decided } from "#lib/decision/decided.ts";
  import {
    describe,
    isIpLiteral,
    narrowest,
    narrowestFor,
    needsConfirm,
    type DurationSecs,
    type Choice,
    type Effect,
  } from "#lib/decision/model.ts";
  import {
    planDetail,
    planGroupAction,
    type GroupPlan,
  } from "#lib/decision/group-action.ts";
  import { globalSettings } from "#lib/stores/global-settings.svelte.ts";
  import { pending as defaultStore } from "#lib/stores/pending.svelte.ts";
  import { isOn, setsOnFor, userSetNumber } from "#lib/rules/sets.ts";
  import {
    ruleSets as defaultSets,
    type RuleSetsStore,
  } from "#lib/stores/rule-sets.svelte.ts";
  import type { PendingStore, Row } from "#lib/stores/pending.svelte.ts";
  import { workspaces } from "#lib/stores/workspaces.svelte.ts";
  import { toasts } from "#lib/stores/toasts.svelte.ts";
  import {
    rulesStore as defaultRules,
    type RulesStore,
  } from "#lib/stores/rules.svelte.ts";
  import {
    redundant,
    worthAsking,
    type CoveredRule,
  } from "#lib/rules/covers.ts";
  import type { Rule } from "#lib/rules/model.ts";

  // Everything that happens when someone decides a request, wherever the list is drawn: the
  // "more choices" popover, the confirm for every workspace, the toast with its undo, and where
  // focus goes when the row is gone. The list draws rows (`RequestRow`) and calls `decide` and
  // `more`; this draws the rest.
  let {
    store = defaultStore,
    sets = defaultSets,
    rules = defaultRules,
    heading,
  }: {
    store?: PendingStore;
    /** Your rule sets, for "into rule set" in the popover. */
    sets?: Pick<RuleSetsStore, "sets">;
    /** Asked what a new wildcard rule covers, and to remove what it makes redundant. */
    rules?: Pick<RulesStore, "covers" | "absorb">;
    /** Where focus goes when no row is left. */
    heading: () => HTMLElement | undefined;
  } = $props();

  // The options popover is one instance for the whole list; `shown` keeps its row and anchor
  // through the close, so focus can return to the more-choices button.
  let shown = $state<{ id: number; anchor: HTMLElement } | null>(null);
  let optionsOpen = $state(false);
  let confirming = $state<{ row: Row; choice: Choice } | null>(null);
  let confirmOpen = $state(false);

  const optionsRow = $derived(
    store.rows.find((r) => r.request.id === shown?.id),
  );
  const setChoices = $derived(
    optionsRow
      ? setsOnFor(sets.sets, optionsRow.request.workspace).map((set) => ({
          id: userSetNumber(set) ?? 0,
          name: set.name,
          fill: set.fill,
          everywhere: isOn(set, null),
        }))
      : [],
  );
  const spoken = (id: string) => workspaces.spokenLabelOf(id);
  const confirmText = $derived(
    confirming
      ? describe(
          confirming.choice,
          {
            host: confirming.row.request.host,
            registrableDomain: confirming.row.domain,
            suffixAccepted: confirming.row.request.suffix_offer_accepted,
          },
          spoken(confirming.row.request.workspace),
        )
      : "",
  );

  const rowElement = (id: number) =>
    document.querySelector<HTMLElement>(`[data-request-id="${id}"]`);

  /** The id of the row after (else before) this one, in the order the page shows them. */
  function neighbourOf(id: number): number | null {
    const ids = [
      ...document.querySelectorAll<HTMLElement>("[data-request-id]"),
    ].map((el) => Number(el.dataset["requestId"]));
    const at = ids.indexOf(id);
    return at < 0 ? null : (ids[at + 1] ?? ids[at - 1] ?? null);
  }

  async function settleFocus(nextId: number | null) {
    await tick();
    const active = document.activeElement;
    if (active && active !== document.body && document.contains(active)) return;
    if (nextId !== null) rowElement(nextId)?.focus();
    else heading()?.focus();
  }

  // The row stays listed until the API answers, so a second click or key press on it would send a
  // second decision that fails as already decided.
  const deciding = new SvelteSet<number>();

  async function submit(row: Row, choice: Choice, confirmed: boolean) {
    const id = row.request.id;
    if (deciding.has(id)) return;
    deciding.add(id);
    const nextId = neighbourOf(id);
    let result;
    try {
      result = await store.decide(row, choice, confirmed);
    } finally {
      deciding.delete(id);
    }
    if (!result.ok) {
      toasts.push(result.message, { tone: "error", ms: 8000 });
      if (result.reason === "stale") await settleFocus(nextId);
      return;
    }
    const d = result.decided;
    const extra =
      d.alsoClosed > 0
        ? `; also closed ${d.alsoClosed} other ${d.alsoClosed === 1 ? "request" : "requests"}`
        : "";
    toasts.push(`${decidedSentence(d, undefined, spoken)}${extra}.`, {
      action: { label: "Undo", run: () => undo(d) },
    });
    await settleFocus(nextId);
    if (d.patternKind === "suffix") await askAboutCovered(d);
  }

  // A wildcard decided here may cover rules made earlier (R-72): the rule and what it covers.
  // Set before the question opens; the dialog is closed until then.
  let covering = $state<Pick<Rule, "id" | "pattern" | "pattern_kind">>({
    id: 0,
    pattern: "",
    pattern_kind: "exact",
  });
  let covered = $state.raw<CoveredRule[]>([]);
  let coveredOpen = $state(false);
  // Set while the question is about a whole group decision (R-72): its title, and which rule of the
  // batch covers each listed rule (an absorb call names one covering rule).
  let coveredTitle = $state<string | undefined>(undefined);
  let coveredBy: { by: number; id: number }[] = [];

  async function askAboutCovered(d: Decided) {
    const found = await rules.covers(d.ruleId);
    if (found === null || !worthAsking(found)) return;
    covering = {
      id: d.ruleId,
      pattern: d.pattern,
      pattern_kind: d.patternKind,
    };
    covered = found;
    coveredTitle = undefined;
    coveredBy = [];
    coveredOpen = true;
  }

  /**
   * One question for a whole group decision: what the suffix rules it made cover, together. The
   * rules the batch made itself are never offered (a wider one covers a narrower one made a step
   * earlier), and a rule two of them cover is listed once.
   */
  async function askAboutBatch(done: readonly Decided[]) {
    const made = new Set(done.map((d) => d.ruleId));
    const found: CoveredRule[] = [];
    const by: { by: number; id: number }[] = [];
    for (const d of done.filter((x) => x.patternKind === "suffix")) {
      for (const c of (await rules.covers(d.ruleId)) ?? []) {
        if (made.has(c.rule.id) || found.some((f) => f.rule.id === c.rule.id)) {
          continue;
        }
        found.push(c);
        by.push({ by: d.ruleId, id: c.rule.id });
      }
    }
    const k = redundant(found).length;
    if (!worthAsking(found)) return;
    covering = { id: 0, pattern: "", pattern_kind: "exact" };
    covered = found;
    coveredBy = by;
    coveredTitle =
      k > 0
        ? `Also remove ${k} ${k === 1 ? "rule" : "rules"} ${done.length === 1 ? "that this rule covers" : "that these rules cover"}?`
        : "These rules now override rules of the other effect";
    coveredOpen = true;
  }

  async function removeCovered(ids: number[]): Promise<string | null> {
    const rule = covering;
    if (coveredTitle !== undefined) return removeCoveredByBatch(ids);
    const result = await rules.absorb(rule.id, ids);
    if (!result.ok) return result.message;
    toasts.push(
      `Removed ${ids.length} ${ids.length === 1 ? "rule" : "rules"} covered by ${patternLabel(rule)}.`,
    );
    return null;
  }

  async function removeCoveredByBatch(ids: number[]): Promise<string | null> {
    for (const by of new Set(coveredBy.map((c) => c.by))) {
      const own = coveredBy
        .filter((c) => c.by === by && ids.includes(c.id))
        .map((c) => c.id);
      const result = await rules.absorb(by, own);
      if (!result.ok) return result.message;
    }
    toasts.push(
      `Removed ${ids.length} ${ids.length === 1 ? "rule" : "rules"} covered by the new rules.`,
    );
    return null;
  }

  /** Takes a decision back: the rule goes and the request is listed again. */
  export async function undo(d: Decided) {
    const result = await store.undo(d);
    toasts.push(
      result.ok
        ? `Undone: ${decidedSentence(d, undefined, spoken)}. The request is back in the list.`
        : result.message,
      { ms: result.ok ? 5000 : 8000, tone: result.ok ? "info" : "error" },
    );
  }

  // "Allow all N" / "Deny all N" for a group: one confirm naming the rules, then one call per rule.
  let groupPlan = $state.raw<GroupPlan>({
    effect: "allow",
    steps: [],
    count: 0,
    skipped: 0,
  });
  let groupOpen = $state(false);
  let groupWorking = $state(false);

  const groupWho = (plan: GroupPlan) => {
    const workspaceIds = [...new Set(plan.steps.map((s) => s.workspace))];
    const [first] = workspaceIds;
    return workspaceIds.length === 1 && first !== undefined
      ? `workspace ${spoken(first)}`
      : `${workspaceIds.length} workspaces`;
  };
  const groupSummary = $derived.by(() => {
    const plan = groupPlan;
    const verb = plan.effect === "allow" ? "Allow" : "Deny";
    const rules = plan.steps.length;
    return `${verb} ${plan.count} waiting ${plan.count === 1 ? "request" : "requests"} with ${rules} ${rules === 1 ? "rule" : "rules"} for ${groupWho(plan)}, permanently`;
  });

  /** Asks first, then decides every row of a group: the rules are the narrowest that cover them (see `planGroupAction`). */
  export function decideGroup(rows: readonly Row[], effect: Effect) {
    optionsOpen = false;
    const plan = planGroupAction(effect, rows, (r) =>
      store.blockedBy(r.request),
    );
    if (plan.steps.length === 0) return;
    groupPlan = plan;
    groupOpen = true;
  }

  async function runGroup() {
    const plan = groupPlan;
    groupWorking = true;
    const done: Decided[] = [];
    let failure: string | null = null;
    try {
      for (const step of plan.steps) {
        // A wider rule made earlier in the run may have closed this one's rows already.
        const row = store.rows.find((r) => r.request.id === step.leadId);
        if (!row) continue;
        const result = await store.decide(
          row,
          {
            ...narrowest(plan.effect),
            match: step.parent === null ? "exact" : "suffix",
          },
          false,
          step.parent ?? undefined,
        );
        if (result.ok) done.push(result.decided);
        else if (result.reason !== "stale") {
          failure = result.message;
          break;
        }
      }
    } finally {
      groupWorking = false;
      groupOpen = false;
    }
    if (failure !== null) {
      toasts.push(
        `Stopped after ${done.length} of ${plan.steps.length} rules: ${failure}`,
        { tone: "error", ms: 8000 },
      );
    }
    if (done.length > 0) {
      const closed = done.reduce((n, d) => n + 1 + d.alsoClosed, 0);
      const verb = plan.effect === "allow" ? "Allowed" : "Denied";
      toasts.push(
        `${verb} ${closed} ${closed === 1 ? "request" : "requests"} with ${done.length} ${done.length === 1 ? "rule" : "rules"}: ${done
          .slice(0, 3)
          .map((d) =>
            patternLabel({ pattern: d.pattern, pattern_kind: d.patternKind }),
          )
          .join(", ")}${done.length > 3 ? ", ..." : ""}.`,
        {
          action: { label: "Undo all", run: () => undoAll(done) },
          // Long enough to read a dozen names and reach the button.
          ms: 30_000,
        },
      );
    }
    await settleFocus(null);
    if (done.length > 0) await askAboutBatch(done);
  }

  /** Takes a whole group decision back, newest rule first. */
  async function undoAll(all: Decided[]) {
    let failed = 0;
    for (const d of [...all].reverse()) {
      if (!(await store.undo(d)).ok) failed += 1;
    }
    toasts.push(
      failed === 0
        ? `Undone: ${all.length} ${all.length === 1 ? "rule" : "rules"}. The requests are back in the list.`
        : `Puddle couldn't undo ${failed} of ${all.length} rules. They are listed on the Rules page.`,
      { ms: failed === 0 ? 5000 : 8000, tone: failed === 0 ? "info" : "error" },
    );
  }

  /** Opens the more-choices popover on a row's more-choices button, or closes it if it is open there. */
  export function more(row: Row, anchor: HTMLElement) {
    menuOpen = false;
    if (optionsOpen && shown?.id === row.request.id) {
      optionsOpen = false;
      return;
    }
    shown = { id: row.request.id, anchor };
    optionsOpen = true;
  }

  // The duration menu of Allow or Deny is one instance too, with its own row, effect and anchor.
  let menu = $state<{ id: number; effect: Effect; anchor: HTMLElement } | null>(
    null,
  );
  let menuOpen = $state(false);
  const menuRow = $derived(store.rows.find((r) => r.request.id === menu?.id));

  /** Opens the duration menu of Allow or Deny on a row's caret, or closes it if it is open there. */
  export function durations(row: Row, effect: Effect, anchor: HTMLElement) {
    optionsOpen = false;
    if (menuOpen && menu?.id === row.request.id && menu.effect === effect) {
      menuOpen = false;
      return;
    }
    menu = { id: row.request.id, effect, anchor };
    menuOpen = true;
  }

  /** Which duration menu is open on this row: `"allow"`, `"deny"` or `null`. */
  export function menuOpenFor(id: number): Effect | null {
    return menuOpen && menu?.id === id ? menu.effect : null;
  }

  function pickDuration(row: Row, effect: Effect, secs: DurationSecs) {
    menuOpen = false;
    decide(row, narrowestFor(effect, secs));
  }

  /** Whether the popover is open on this row. */
  export function optionsOpenFor(id: number): boolean {
    return optionsOpen && shown?.id === id;
  }

  /** Decides now, or asks first when the choice covers every workspace. */
  export function decide(row: Row, choice: Choice) {
    optionsOpen = false;
    const global = needsConfirm(choice);
    if (global && (globalSettings.view?.ui.confirm_global_rules ?? true)) {
      confirming = { row, choice };
      confirmOpen = true;
      return;
    }
    // With the Settings switch off the user has chosen not to be asked; the API still gets the confirmation flag.
    void submit(row, choice, global);
  }

  function confirmed() {
    const pendingChoice = confirming;
    confirming = null;
    if (pendingChoice)
      void submit(pendingChoice.row, pendingChoice.choice, true);
  }
</script>

<ConfirmDialog
  bind:open={groupOpen}
  title={`${groupPlan.effect === "deny" ? "Deny" : "Allow"} all ${groupPlan.count}?`}
  summary={groupSummary}
  detail={planDetail(groupPlan)}
  confirmLabel={groupPlan.effect === "deny" ? "Deny all" : "Allow all"}
  tone={groupPlan.effect === "deny" ? "deny" : "allow"}
  working={groupWorking}
  holdOpen
  onConfirm={() => void runGroup()}
/>
<ConfirmDialog
  bind:open={confirmOpen}
  title={confirming?.choice.effect === "deny"
    ? "Deny for every workspace?"
    : "Allow for every workspace?"}
  summary={confirmText}
  detail={confirming?.choice.ruleSet
    ? "The rule set is on for every workspace you have now and any you create later, except where you switched it off. You can undo it right after, or delete the entry on the Rules page."
    : "This covers every workspace you have now and any you create later. You can undo it right after, or delete the rule on the Rules page."}
  confirmLabel={confirming?.choice.effect === "deny"
    ? "Deny in every workspace"
    : "Allow in every workspace"}
  tone={confirming?.choice.effect === "deny" ? "deny" : "allow"}
  onConfirm={confirmed}
  onCancel={() => {
    confirming = null;
  }}
/>
<CoveredRulesDialog
  bind:open={coveredOpen}
  rule={covering}
  title={coveredTitle}
  covers={covered}
  onRemove={removeCovered}
/>
{#if menuRow && menu}
  <DurationMenu
    bind:open={menuOpen}
    effect={menu.effect}
    host={menuRow.request.host}
    anchor={menu.anchor}
    onPick={(secs) => pickDuration(menuRow, menu!.effect, secs)}
    onClose={() => {
      menuOpen = false;
    }}
  />
{/if}
{#if optionsRow}
  <OptionsPopover
    open={optionsOpen}
    target={{
      host: optionsRow.request.host,
      registrableDomain: optionsRow.domain,
      suffixAccepted: optionsRow.request.suffix_offer_accepted,
    }}
    workspace={optionsRow.request.workspace}
    anchor={shown?.anchor ?? null}
    exactOnly={isIpLiteral(optionsRow.request.host) ||
      optionsRow.request.exact_only}
    sets={optionsRow.request.exact_only ? [] : setChoices}
    onDecide={(choice) => decide(optionsRow, choice)}
    onClose={() => {
      optionsOpen = false;
    }}
  />
{/if}
