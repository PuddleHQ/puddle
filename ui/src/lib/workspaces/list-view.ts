// SPDX-License-Identifier: AGPL-3.0-or-later
// The workspace list's view: which workspaces a typed filter leaves in, the order the sort menu
// picks, and that choice remembered in the browser's storage. The choice is a view preference, not
// a setting, so it lives only here (like the Inbox filter); every storage access is guarded.
import type { StorageLike } from "#lib/theme/theme.ts";
import { sortWorkspaces, type Workspace } from "./model.ts";

export type SortOrder = "name" | "status" | "created";

export const SORT_KEY = "puddle.workspaces.sort";
export const SORT_ORDERS: readonly { value: SortOrder; label: string }[] = [
  { value: "name", label: "Name" },
  { value: "status", label: "Running first" },
  { value: "created", label: "Newest first" },
];

export function isSortOrder(value: unknown): value is SortOrder {
  return SORT_ORDERS.some((o) => o.value === value);
}

/** The workspaces whose name or any repository address holds every word typed, ignoring case. */
export function filterWorkspaces(
  list: readonly Workspace[],
  typed: string,
): Workspace[] {
  const words = typed.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [...list];
  return list.filter((w) => {
    const hay = [w.name, ...w.repositories.map((r) => r.url)]
      .join("\n")
      .toLowerCase();
    return words.every((word) => hay.includes(word));
  });
}

/** A sorted copy: by name; running ones first, then by name; or newest created first. */
export function orderWorkspaces(
  list: readonly Workspace[],
  order: SortOrder,
): Workspace[] {
  const byName = sortWorkspaces(list);
  if (order === "name") return byName;
  const rank = (w: Workspace) => (w.status === "running" ? 0 : 1);
  // Array.sort is stable, so equal rows keep their name order.
  return order === "status"
    ? byName.sort((a, b) => rank(a) - rank(b))
    : byName.sort((a, b) => b.created_at - a.created_at);
}

export function loadSort(storage: StorageLike | undefined): SortOrder {
  try {
    const stored = storage?.getItem(SORT_KEY);
    return isSortOrder(stored) ? stored : "name";
  } catch {
    return "name";
  }
}

export function saveSort(
  storage: StorageLike | undefined,
  order: SortOrder,
): void {
  try {
    storage?.setItem(SORT_KEY, order);
  } catch {
    // Not remembered; the order still applies for this page.
  }
}
