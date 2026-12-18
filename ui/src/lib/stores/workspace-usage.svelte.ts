// SPDX-License-Identifier: AGPL-3.0-or-later
// One workspace's CPU, memory and root-disk use for the Overview's resource bars. The host samples
// about once a second whether or not anyone looks, so this reads only while the page is on screen
// and the tab is visible: every few seconds, and not at all while the tab is hidden.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import type { components } from "#lib/api/schema.d.ts";

export type WorkspaceUsage = components["schemas"]["WorkspaceUsage"];
type StoreApi = Pick<ApiClient, "GET">;

/** How often a visible page asks. */
export const USAGE_POLL_MS = 3000;

export class WorkspaceUsageStore {
  /** The last answer; `null` until the first one, and after the workspace changed. */
  usage = $state.raw<WorkspaceUsage | null>(null);
  /** The last read failed (the figures on screen may be old). */
  failed = $state(false);
  #ticket = 0;
  readonly #api: StoreApi;
  readonly #pollMs: number;

  constructor(api: StoreApi = defaultApi, pollMs: number = USAGE_POLL_MS) {
    this.#api = api;
    this.#pollMs = pollMs;
  }

  /** Reads workspace `id` once. A slow answer never overwrites a newer one. */
  async load(id: string): Promise<void> {
    const ticket = ++this.#ticket;
    try {
      const { data } = await this.#api.GET("/api/workspaces/{id}/usage", {
        params: { path: { id } },
      });
      if (ticket !== this.#ticket) return;
      this.failed = !data;
      if (data) this.usage = data;
    } catch {
      if (ticket === this.#ticket) this.failed = true;
    }
  }

  /**
   * Reads workspace `id` now and, when `live`, again every few seconds while the tab is visible
   * (a hidden tab reads once more as it comes back). Not live reads once: a stopped workspace's
   * figures do not change. Returns the function that stops it.
   */
  watch(id: string, live: boolean): () => void {
    this.usage = null;
    this.failed = false;
    void this.load(id);
    if (!live) return () => void ++this.#ticket;
    const tick = () => {
      if (!document.hidden) void this.load(id);
    };
    const timer = setInterval(tick, this.#pollMs);
    document.addEventListener("visibilitychange", tick);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
      ++this.#ticket;
    };
  }
}
