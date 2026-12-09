// SPDX-License-Identifier: AGPL-3.0-or-later
// "Allow all N" and "Deny all N" for an inbox group, as pure functions: the
// rows of a group go in, the rules a click would make come out. The rule for each host is the
// narrowest one that still answers a burst: a suffix only where two or more waiting hosts share a
// parent BELOW their registrable domain (`*.vsblob.vsassets.io`, never `*.vsassets.io`), an exact
// host otherwise. A provider suffix such as `blob.core.windows.net` is a public suffix list entry
// (R-4 refuses a suffix rule there), so its accounts are their own groups and become exact hosts.
import { isIpLiteral, type Effect } from "#lib/decision/model.ts";
import type { Group, Row } from "#lib/stores/pending.svelte.ts";

/** One call to the API: one rule, made for the lead row, that also closes `rowIds`' siblings. */
export interface GroupStep {
  workspace: string;
  /** `.vsblob.vsassets.io` for a suffix rule (shown `*.vsblob.vsassets.io`), `null` for the exact host of the lead row. */
  parent: string | null;
  /** The pattern as shown: `*.vsblob.vsassets.io` or the host. */
  label: string;
  /** The row the call is made for. */
  leadId: number;
  /** Every row this rule covers, the lead included. */
  rowIds: number[];
}

export interface GroupPlan {
  effect: Effect;
  steps: GroupStep[];
  /** Rows the plan decides. */
  count: number;
  /** Rows left out: an allow the service says is blocked (a local destination switched off). */
  skipped: number;
}

const parentOf = (host: string): string => host.slice(host.indexOf("."));

/** The parent a host could share a suffix rule at, or `null`: IP literals and exact-only rows have none. */
function sharedParent(row: Row): string | null {
  const host = row.request.host.toLowerCase();
  if (row.request.exact_only || isIpLiteral(host)) return null;
  if (!host.includes(".")) return null;
  const parent = parentOf(host);
  // Strictly below the registrable domain: `.vsassets.io` is the domain's own suffix, the broad one.
  const own = `.${row.domain.toLowerCase()}`;
  return parent !== own && parent.endsWith(own) ? parent : null;
}

/** Rows under one key; the first is the lead, so a bucket is never empty. */
interface Bucket {
  lead: Row;
  rows: Row[];
}

function addTo(map: Map<string, Bucket>, key: string, row: Row) {
  const bucket = map.get(key);
  if (bucket) bucket.rows.push(row);
  else map.set(key, { lead: row, rows: [row] });
}

/** The rules an "all" click on these rows makes. Nothing here reaches beyond the rows' workspaces. */
export function planGroupAction(
  effect: Effect,
  rows: readonly Row[],
  blockedBy: (row: Row) => unknown = () => null,
): GroupPlan {
  const eligible = rows.filter((r) => effect === "deny" || !blockedBy(r));
  const steps: GroupStep[] = [];
  const workspaces = [...new Set(eligible.map((r) => r.request.workspace))];
  for (const workspace of workspaces) {
    const own = eligible.filter((r) => r.request.workspace === workspace);
    const atParent = new Map<string, Bucket>();
    for (const row of own) {
      const parent = sharedParent(row);
      if (parent !== null) addTo(atParent, parent, row);
    }
    // A row has one shared parent, but a wider rule still covers the rows of a narrower one: narrowest first.
    const left = new Set(own);
    const widest = (a: string, b: string) =>
      b.split(".").length - a.split(".").length;
    for (const [parent, { lead, rows: covered }] of [...atParent].sort(
      ([a], [b]) => widest(a, b),
    )) {
      if (new Set(covered.map((r) => r.request.host.toLowerCase())).size < 2) {
        continue;
      }
      for (const row of covered) left.delete(row);
      steps.push({
        workspace,
        parent,
        label: `*${parent}`,
        leadId: lead.request.id,
        rowIds: covered.map((r) => r.request.id),
      });
    }
    const byHost = new Map<string, Bucket>();
    for (const row of left) addTo(byHost, row.request.host.toLowerCase(), row);
    for (const [host, { lead, rows: same }] of byHost) {
      steps.push({
        workspace,
        parent: null,
        label: host,
        leadId: lead.request.id,
        rowIds: same.map((r) => r.request.id),
      });
    }
  }
  return {
    effect,
    steps,
    count: eligible.length,
    skipped: rows.length - eligible.length,
  };
}

/** The rules a plan names, one label each, in the order they are made. */
export function planLabels(plan: GroupPlan): string[] {
  return plan.steps.map((s) =>
    s.parent === null ? s.label : `${s.label} (${s.rowIds.length} waiting)`,
  );
}

/** At most this many rules are named in the confirm; the rest are counted. */
const NAMED = 12;

/** The confirm's detail line: the rules, a dozen at most. */
export function planDetail(plan: GroupPlan): string {
  const labels = planLabels(plan);
  const shown = labels.slice(0, NAMED).join(", ");
  const more = labels.length - NAMED;
  const rules = more > 0 ? `${shown}, and ${more} more` : shown;
  const skipped =
    plan.skipped > 0
      ? ` ${plan.skipped} ${plan.skipped === 1 ? "request stays" : "requests stay"} waiting: its destination is switched off in Settings.`
      : "";
  return `Rules: ${rules}.${skipped} Each rule covers every port. You can undo all of them right after, or delete a rule on the Rules page.`;
}

/**
 * Inbox groups with the singleton groups of one provider joined. A registrable domain is a
 * group, and a provider suffix such as `blob.core.windows.net` makes every account its own
 * registrable domain, so a burst of accounts is a dozen groups of one. Singleton groups that
 * share the parent of their host, two or more of them, are shown as one group named for that
 * parent (three labels or more). The group action then makes exact rules: no rule here is wider than a host.
 */
export function joinProviderGroups(groups: readonly Group[]): Group[] {
  const byParent = new Map<string, Group[]>();
  for (const group of groups) {
    const [only] = group.rows;
    if (group.rows.length !== 1 || !only) continue;
    const host = only.request.host.toLowerCase();
    if (host !== group.domain.toLowerCase() || isIpLiteral(host)) continue;
    if (!host.includes(".")) continue;
    const parent = parentOf(host).slice(1);
    // Three labels or more: the UI has no public suffix list, and `com`, `co.uk` or `github.io`
    // would join unrelated sites. A shorter provider suffix stays a group of one per account.
    if (parent.split(".").length < 3) continue;
    byParent.set(parent, [...(byParent.get(parent) ?? []), group]);
  }
  const joined = new Map<Group, string>();
  for (const [parent, members] of byParent) {
    if (members.length < 2) continue;
    for (const member of members) joined.set(member, parent);
  }
  const out: Group[] = [];
  const placed = new Map<string, Group>();
  for (const group of groups) {
    const parent = joined.get(group);
    if (parent === undefined) {
      out.push(group);
      continue;
    }
    const at = placed.get(parent);
    if (at) at.rows.push(...group.rows);
    else {
      const merged: Group = { domain: parent, rows: [...group.rows] };
      placed.set(parent, merged);
      out.push(merged);
    }
  }
  return out;
}
