// SPDX-License-Identifier: AGPL-3.0-or-later
// The rules screen's state: every rule the API holds, and the three things a user does to one
// (add, edit, change the expiry, delete).
//
// Live data: it listens to the shell's event stream for `rules_changed` and refetches. Until the
// API sends that event it polls every 10 s; the first one it sees turns the poll down to a slow
// safety refresh. A resync (`lagged`, reconnect) refetches too.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import type { components } from "#lib/api/schema.d.ts";
import { isRulesChanged } from "#lib/rules/events.ts";
import { sentence } from "#lib/format/sentence.ts";
import type { Rule } from "#lib/rules/model.ts";
import { batches, type CoveredRule } from "#lib/rules/covers.ts";
import { live, type LiveSource } from "./live.svelte.ts";
import { readFailure, SERVICE_DOWN } from "./read-failure.ts";

export type NewRule = components["schemas"]["NewRuleRequest"];
export type UpdateRule = components["schemas"]["UpdateRuleRequest"];
export type Status = "loading" | "ready" | "failed";

/**
 * `pattern`: the server refused the pattern or expiry; `confirm`: the pattern is a provider's
 * shared suffix, which the user must confirm first; `form`: anything else.
 */
export interface ServerError {
  field: "pattern" | "confirm" | "form";
  message: string;
}

function refusedField(
  status: number,
  field: string | null | undefined,
): ServerError["field"] {
  if (field === "confirm_provider_suffix") return "confirm";
  return status === 422 ? "pattern" : "form";
}

export type AddResult =
  { ok: true; rule: Rule } | ({ ok: false } & ServerError);

export type ChangeResult = { ok: true } | { ok: false; message: string };

type StoreApi = Pick<ApiClient, "GET" | "POST" | "PUT" | "DELETE">;

export interface RulesDeps {
  api?: StoreApi;
  source?: LiveSource;
  /** Poll while the API sends no rule events. */
  pollMs?: number;
  /** Poll once rule events have been seen. */
  slowPollMs?: number;
  /** Told after a change that may have closed open requests (the nav badge). */
  onDecidedElsewhere?: () => void;
}

const DOWN = "Puddle's service isn't answering.";

export class RulesStore {
  rules = $state.raw<Rule[]>([]);
  status = $state<Status>("loading");
  /** Why the last read of the rules failed; `null` once a read works. */
  loadError = $state<string | null>(null);

  readonly #api: StoreApi;
  readonly #source: LiveSource | undefined;
  readonly #pollMs: number;
  readonly #slowPollMs: number;
  readonly #onChange: (() => void) | undefined;
  #sawEvents = false;
  #refreshing: Promise<void> | null = null;
  #again = false;
  /** Counts changes made here, which a read that started earlier must not undo. */
  #writes = 0;

  constructor(deps: RulesDeps = {}) {
    this.#api = deps.api ?? defaultApi;
    this.#source = deps.source;
    this.#pollMs = deps.pollMs ?? 10_000;
    this.#slowPollMs = deps.slowPollMs ?? 60_000;
    this.#onChange = deps.onDecidedElsewhere;
  }

  /** Reads every rule; never throws. Calls that overlap share one run, and one more follows. */
  refresh(): Promise<void> {
    if (this.#refreshing) {
      this.#again = true;
      return this.#refreshing;
    }
    this.#refreshing = this.#load().finally(() => {
      this.#refreshing = null;
      if (this.#again) {
        this.#again = false;
        void this.refresh();
      }
    });
    return this.#refreshing;
  }

  async #load(): Promise<void> {
    const writes = this.#writes;
    try {
      const { data, error, response } = await this.#api.GET("/api/rules");
      if (data && writes !== this.#writes) {
        // Older than a change made here: read once more instead of showing it.
        this.#again = true;
      } else if (data) {
        this.rules = data.rules;
        this.loadError = null;
        this.status = "ready";
      } else {
        this.loadError = readFailure(error, response);
        if (this.status === "loading") this.status = "failed";
      }
    } catch {
      this.loadError = SERVICE_DOWN;
      if (this.status === "loading") this.status = "failed";
    }
  }

  /** Creates a rule. The server's refusals (public suffix, bad pattern) come back as text. */
  async add(rule: NewRule): Promise<AddResult> {
    try {
      const { data, error, response } = await this.#api.POST("/api/rules", {
        body: rule,
      });
      if (!data) {
        const field = refusedField(response.status, error?.field);
        return {
          ok: false,
          field,
          message: sentence(error?.message ?? "Puddle refused the rule"),
        };
      }
      this.#writes += 1;
      this.rules = [data, ...this.rules.filter((r) => r.id !== data.id)];
      this.#onChange?.();
      return { ok: true, rule: data };
    } catch {
      return { ok: false, field: "form", message: DOWN };
    }
  }

  /**
   * Edits a rule in place: `rule` is the whole of what it should say now. The server's refusals
   * (public suffix, a workspace or set that is gone) come back as text, like `add`.
   */
  async update(id: number, rule: UpdateRule): Promise<AddResult> {
    try {
      const { data, error, response } = await this.#api.PUT("/api/rules/{id}", {
        params: { path: { id } },
        body: rule,
      });
      if (!data) {
        // A 404 names the rule, the workspace or the rule set that is not there; the server's
        // words say which, and a read shows whether the rule itself is gone.
        if (response.status === 404) void this.refresh();
        const field = refusedField(response.status, error?.field);
        return {
          ok: false,
          field,
          message: sentence(error?.message ?? "Puddle refused the change"),
        };
      }
      this.#writes += 1;
      this.rules = this.rules.map((r) => (r.id === id ? data : r));
      this.#onChange?.();
      return { ok: true, rule: data };
    } catch {
      return { ok: false, field: "form", message: DOWN };
    }
  }

  /** Changes when a rule ends; `null` makes it permanent. */
  async setExpiry(id: number, expiresAt: number | null): Promise<ChangeResult> {
    try {
      const { data, error, response } = await this.#api.PUT(
        "/api/rules/{id}/expiry",
        { params: { path: { id } }, body: { expires_at: expiresAt } },
      );
      if (!data) {
        if (response.status === 404) {
          this.rules = this.rules.filter((r) => r.id !== id);
          return { ok: false, message: "That rule is already gone." };
        }
        return {
          ok: false,
          message: sentence(error?.message ?? "Puddle refused the change"),
        };
      }
      this.#writes += 1;
      this.rules = this.rules.map((r) => (r.id === id ? data : r));
      return { ok: true };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /** Switches a rule on or off; an off rule is kept and never matches. */
  async setEnabled(id: number, enabled: boolean): Promise<ChangeResult> {
    try {
      const { data, error, response } = await this.#api.PUT(
        "/api/rules/{id}/enabled",
        { params: { path: { id } }, body: { enabled } },
      );
      if (!data) {
        if (response.status === 404) {
          this.rules = this.rules.filter((r) => r.id !== id);
          return { ok: false, message: "That rule is already gone." };
        }
        return {
          ok: false,
          message: sentence(error?.message ?? "Puddle refused the change"),
        };
      }
      this.#writes += 1;
      this.rules = this.rules.map((r) => (r.id === id ? data : r));
      this.#onChange?.();
      return { ok: true };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /** Deletes a rule. A rule that is already gone counts as deleted. */
  async remove(id: number): Promise<ChangeResult> {
    try {
      const { response } = await this.#api.DELETE("/api/rules/{id}", {
        params: { path: { id } },
      });
      if (!response.ok && response.status !== 404) {
        return { ok: false, message: "Puddle couldn't delete that rule." };
      }
      this.#writes += 1;
      this.rules = this.rules.filter((r) => r.id !== id);
      return { ok: true };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /**
   * The rules rule `id` covers, each with what it does next to it; `null` when they can't be
   * read, so a save goes on without asking.
   */
  async covers(id: number): Promise<CoveredRule[] | null> {
    try {
      const { data } = await this.#api.GET("/api/rules/{id}/covers", {
        params: { path: { id } },
      });
      return data?.covers ?? null;
    } catch {
      return null;
    }
  }

  /** Removes covered rules that rule `id` makes redundant; the server refuses any other. */
  async absorb(id: number, ids: readonly number[]): Promise<ChangeResult> {
    try {
      for (const batch of batches(ids)) {
        const { data, error } = await this.#api.POST("/api/rules/{id}/absorb", {
          params: { path: { id } },
          body: { ids: batch },
        });
        if (!data) {
          void this.refresh();
          return {
            ok: false,
            message: sentence(
              error?.message ?? "Puddle couldn't remove the covered rules",
            ),
          };
        }
        const gone = data.removed.map((r) => r.id);
        this.#writes += 1;
        this.rules = this.rules.filter((r) => !gone.includes(r.id));
      }
      return { ok: true };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /** Starts listening and polling; returns the function that stops both. */
  start(): () => void {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const unsubscribe = this.#source?.subscribe({
      event: (event) => {
        if (!isRulesChanged(event)) return;
        this.#sawEvents = true;
        void this.refresh();
      },
      resync: () => void this.refresh(),
    });
    const tick = () => {
      timer = setTimeout(
        () => {
          if (stopped) return;
          void this.refresh().finally(tick);
        },
        this.#sawEvents ? this.#slowPollMs : this.#pollMs,
      );
    };
    void this.refresh().finally(() => {
      if (!stopped) tick();
    });
    return () => {
      stopped = true;
      clearTimeout(timer);
      unsubscribe?.();
    };
  }
}

export const rulesStore = new RulesStore({
  source: live,
  onDecidedElsewhere: () => void live.refresh(),
});
