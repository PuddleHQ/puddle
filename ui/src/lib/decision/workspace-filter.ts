// SPDX-License-Identifier: AGPL-3.0-or-later
// The Inbox's per-workspace filter: which requests a chosen workspace leaves in the list, the
// counts the chips show, and the choice remembered in the browser's storage. The choice is a
// view preference, not a setting, so it lives only here; every storage access is guarded.
import type { Row } from "#lib/stores/pending.svelte.ts";
import type { StorageLike } from "#lib/theme/theme.ts";

export const INBOX_FILTER_KEY = "puddle.inbox.workspace";

/** The rows of one workspace, or all of them when none is chosen. */
export function filterRows(
  rows: readonly Row[],
  workspace: string | null,
): Row[] {
  return workspace === null
    ? [...rows]
    : rows.filter((r) => r.request.workspace === workspace);
}

/** How many requests each workspace has waiting, by workspace id. */
export function countByWorkspace(rows: readonly Row[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (const { request } of rows) {
    counts.set(request.workspace, (counts.get(request.workspace) ?? 0) + 1);
  }
  return counts;
}

export function loadInboxFilter(
  storage: StorageLike | undefined,
): string | null {
  try {
    const stored = storage?.getItem(INBOX_FILTER_KEY);
    return stored ? stored : null;
  } catch {
    return null;
  }
}

export function saveInboxFilter(
  storage: StorageLike | undefined,
  workspace: string | null,
): void {
  try {
    // An empty value is "all workspaces", so the storage needs no remove call.
    storage?.setItem(INBOX_FILTER_KEY, workspace ?? "");
  } catch {
    // Not remembered; the filter still applies for this page.
  }
}
