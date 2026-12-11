// SPDX-License-Identifier: AGPL-3.0-or-later
// The workspace list's view: which workspaces a typed filter leaves in, the order the sort menu
// picks. The sort is kept in Puddle's settings (`ui.workspace_sort`, see stores/workspace-sort), so
// every browser and the desktop app show the same order; the browser's old copy is read once.
import { sortWorkspaces, type Workspace } from "./model.ts";

/** The part of the browser storage the old copy is read and removed through. */
export type SortStorage = Pick<Storage, "getItem" | "removeItem">;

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

/**
 * The order an older build kept in this browser's storage, or `null` when there is none. The sort
 * is a setting now; this is read once to carry the old choice over.
 */
export function legacySort(storage: SortStorage | undefined): SortOrder | null {
  try {
    const stored = storage?.getItem(SORT_KEY);
    return isSortOrder(stored) ? stored : null;
  } catch {
    return null;
  }
}

/** Forgets the browser's copy of the order once the setting holds it. */
export function forgetLegacySort(storage: SortStorage | undefined): void {
  try {
    storage?.removeItem(SORT_KEY);
  } catch {
    // Left in place; it is only read again while the setting is empty.
  }
}
