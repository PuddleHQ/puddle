// SPDX-License-Identifier: AGPL-3.0-or-later
import { vi } from "vitest";

/**
 * Lets everything already started finish: the awaits inside a store load, a
 * fake request and its follow-up. Use it before asserting that something did
 * not happen ("ignores a foreign event"); a single `await Promise.resolve()`
 * is shorter than one load, so that assertion would hold even if the event did
 * trigger a reload.
 */
export async function settle(): Promise<void> {
  for (let i = 0; i < 50; i += 1) await Promise.resolve();
  if (!vi.isFakeTimers())
    await new Promise((resolve) => setTimeout(resolve, 20));
}
