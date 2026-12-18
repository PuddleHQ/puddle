// SPDX-License-Identifier: AGPL-3.0-or-later
// The destinations one workspace tried in the last hour that Puddle refuses by design (UDP that
// is not DNS, IPv6), read from the audit log: one read per reason with the server's own filters
// (workspace, type, outcome, from, and the reason code as the search text), and again on each
// `audit_appended` event and after a resync.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import { isAuditAppended } from "#lib/audit/events.ts";
import type { AuditEntry } from "#lib/audit/model.ts";
import {
  REFUSED_REASONS,
  REFUSED_WINDOW_MS,
  refusedDestinations,
  type RefusedDestination,
} from "#lib/audit/refused.ts";
import { live, type LiveSource } from "./live.svelte.ts";

type StoreApi = Pick<ApiClient, "GET">;

/** The API's cap per page; a reason with more records than this shows its newest. */
const PAGE = 500;

export interface RefusedDeps {
  api?: StoreApi;
  source?: LiveSource;
  now?: () => number;
}

export class RefusedStore {
  destinations = $state.raw<RefusedDestination[]>([]);
  /** A read failed; the list shows what the last good read found. */
  failed = $state(false);

  readonly #api: StoreApi;
  readonly #source: LiveSource | undefined;
  readonly #now: () => number;
  #workspace = "";
  #running: Promise<void> | null = null;
  #again = false;

  constructor(deps: RefusedDeps = {}) {
    this.#api = deps.api ?? defaultApi;
    this.#source = deps.source;
    this.#now = deps.now ?? Date.now;
  }

  /** Reads the list; never throws. Overlapping calls share one run and one more follows. */
  refresh(): Promise<void> {
    if (this.#running) {
      this.#again = true;
      return this.#running;
    }
    this.#running = this.#read().finally(() => {
      this.#running = null;
      if (this.#again) {
        this.#again = false;
        void this.refresh();
      }
    });
    return this.#running;
  }

  async #read(): Promise<void> {
    const workspace = this.#workspace;
    const from = this.#now() - REFUSED_WINDOW_MS;
    try {
      const entries: AuditEntry[] = [];
      for (const reason of REFUSED_REASONS) {
        const { data } = await this.#api.GET("/api/audit", {
          params: {
            query: {
              workspace,
              type: "connection",
              outcome: "blocked",
              q: reason,
              from,
              limit: PAGE,
            },
          },
        });
        if (!data) {
          if (workspace === this.#workspace) this.failed = true;
          return;
        }
        entries.push(...data.entries);
      }
      if (workspace !== this.#workspace) return;
      this.destinations = refusedDestinations(entries);
      this.failed = false;
    } catch {
      if (workspace === this.#workspace) this.failed = true;
    }
  }

  /** Starts reading for a workspace; returns the function that stops it. */
  start(workspace: string): () => void {
    this.#workspace = workspace;
    this.destinations = [];
    this.failed = false;
    const unsubscribe = this.#source?.subscribe({
      event: (event) => {
        if (isAuditAppended(event)) void this.refresh();
      },
      resync: () => void this.refresh(),
    });
    void this.refresh();
    return () => unsubscribe?.();
  }
}

export const refused = new RefusedStore({ source: live });
