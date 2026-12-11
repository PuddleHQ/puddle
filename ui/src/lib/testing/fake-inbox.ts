// SPDX-License-Identifier: AGPL-3.0-or-later
// A stand-in for the API's inbox endpoints, for unit and component tests: it answers the calls
// the inbox store makes in the shape openapi-fetch returns them. Not shipped (tests import it).
import type { components } from "#lib/api/schema.d.ts";
import type { LiveListener, LiveSource } from "#lib/stores/live.svelte.ts";
import { copy } from "./copy.ts";

type Req = components["schemas"]["PendingRequest"];

export function request(id: number, over: Partial<Req> = {}): Req {
  return {
    id,
    workspace: "demo" as Req["workspace"],
    host: `h${id}.example.com`,
    port: 443,
    first_seen: 1_000_000 + id,
    last_seen: 1_000_000 + id,
    attempts: 1,
    state: "requested",
    decided_at: null,
    decided_by: null,
    rule_id: null,
    rule_set: null,
    program: null,
    blocked_by: null,
    company_signal: null,
    exact_only: false,
    suffix_offer_accepted: true,
    purpose: null,
    ...over,
  };
}

export class FakeInbox {
  open: { request: Req; domain: string }[] = [];
  calls: string[] = [];
  /** Set to make every call fail the way a stopped service does. */
  down = false;
  /** What the service says about its per-workspace list limit. */
  openLimit = 1000;
  allowedToday = 0;
  /** Status of `/api/pending/{id}/requests` when it is not a success. */
  requestsStatus: number | null = null;
  /** What `/api/pending/{id}/requests` answers, by request id; none listed reads as no records. */
  requestLists: Record<number, components["schemas"]["PendingRequestList"]> =
    {};
  /** Status for the next decision (`approve`/`deny`), then back to success. */
  nextDecisionStatus: number | null = null;
  /** While set, a decision call waits for it before it is answered. */
  gate: Promise<void> | null = null;
  rules: components["schemas"]["Rule"][] = [];
  #rule = 100;
  /** The requests each rule closed, so an undo can reopen them. */
  #closedBy = new Map<number, { request: Req; domain: string }[]>();
  #reopened = 1000;

  add(req: Req, domain?: string): void {
    this.open.push({
      request: req,
      domain: domain ?? req.host.split(".").slice(-2).join("."),
    });
  }

  private reply(status: number, data?: unknown) {
    const response = { status, ok: status < 400 } as Response;
    return status < 400
      ? { data: copy(data), response }
      : {
          error: {
            error: status === 409 ? "conflict" : "internal",
            message: "refused",
          },
          response,
        };
  }

  GET = async (path: string, init?: unknown) => {
    this.calls.push(`GET ${path}`);
    if (this.down) throw new TypeError("down");
    if (path === "/api/inbox") {
      const groups = new Map<string, Req[]>();
      for (const { request: r, domain } of this.open)
        groups.set(domain, [...(groups.get(domain) ?? []), r]);
      return this.reply(200, {
        groups: [...groups].map(([registrable_domain, requests]) => ({
          registrable_domain,
          requests,
        })),
        open_limit: this.openLimit,
        allowed_today: this.allowedToday,
        since: 0,
      });
    }
    if (path === "/api/pending/{id}/requests") {
      const id = (init as { params: { path: { id: number } } }).params.path.id;
      if (this.requestsStatus !== null) return this.reply(this.requestsStatus);
      return this.reply(200, this.requestLists[id] ?? { groups: [], more: 0 });
    }
    throw new Error(`unexpected GET ${path}`);
  };

  POST = async (
    path: string,
    init: {
      params: { path: { id: number } };
      body: components["schemas"]["DecisionRequest"];
    },
  ) => {
    this.calls.push(`POST ${path}`);
    if (this.down) throw new TypeError("down");
    if (path === "/api/rules/{id}/undo") return this.undo(init.params.path.id);
    if (this.gate) await this.gate;
    const status = this.nextDecisionStatus;
    this.nextDecisionStatus = null;
    if (status !== null) return this.reply(status);
    const id = init.params.path.id;
    const found = this.open.find((o) => o.request.id === id);
    if (!found) return this.reply(404);
    const effect = path.endsWith("approve") ? "allow" : "deny";
    const global = init.body.scope === "global";
    const suffix = init.body.suffix ?? null;
    const covers = (o: { request: Req; domain: string }) =>
      (global || o.request.workspace === found.request.workspace) &&
      (suffix === null
        ? o.request.host === found.request.host
        : o.request.host.endsWith(suffix.slice(1)));
    const closedRows = this.open.filter((o) => covers(o));
    const closed = closedRows
      .filter((o) => o.request.id !== id)
      .map((o) => o.request.id);
    this.open = this.open.filter((o) => !covers(o));
    const rule: components["schemas"]["Rule"] = {
      id: this.#rule++,
      scope:
        init.body.rule_set !== undefined && init.body.rule_set !== null
          ? { type: "set", set: init.body.rule_set }
          : global
            ? { type: "global" }
            : { type: "workspace", workspace: found.request.workspace },
      pattern: suffix ?? found.request.host,
      pattern_kind: suffix === null ? "exact" : "suffix",
      effect,
      expires_at: init.body.expires_in_secs ? 5_000_000 : null,
      created_at: 1,
      created_by: "api",
      source_pending_id: id,
      enabled: true,
      precedence: 5,
    };
    this.rules.push(rule);
    this.#closedBy.set(rule.id, closedRows);
    return this.reply(200, {
      request: {
        ...found.request,
        state: effect === "allow" ? "allowed" : "denied",
      },
      rule,
      also_closed: closed,
    });
  };

  /** The service's undo: the rule goes and each request it closed is open again as a new row. */
  private undo(ruleId: number) {
    const rule = this.rules.find((r) => r.id === ruleId);
    if (!rule) return this.reply(404);
    this.rules = this.rules.filter((r) => r.id !== ruleId);
    const reopened: Req[] = [];
    for (const { request: old, domain } of this.#closedBy.get(ruleId) ?? []) {
      const taken = this.open.some(
        (o) =>
          o.request.workspace === old.workspace &&
          o.request.host === old.host &&
          o.request.port === old.port,
      );
      if (taken) continue;
      const again = { ...old, id: this.#reopened++ };
      this.open.push({ request: again, domain });
      reopened.push(again);
    }
    this.#closedBy.delete(ruleId);
    return this.reply(200, { rule, reopened });
  }

  DELETE = async (path: string, init: { params: { path: { id: number } } }) => {
    this.calls.push(`DELETE ${path}`);
    if (this.down) throw new TypeError("down");
    const id = init.params.path.id;
    const known = this.rules.some((r) => r.id === id);
    this.rules = this.rules.filter((r) => r.id !== id);
    return known ? this.reply(200, {}) : this.reply(404);
  };
}

/** A LiveSource the test drives by hand. */
export class FakeSource implements LiveSource {
  listeners = new Set<LiveListener>();
  subscribe(listener: LiveListener): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }
  emit(event: unknown): void {
    for (const l of this.listeners) l.event?.(event);
  }
  resync(): void {
    for (const l of this.listeners) l.resync?.();
  }
}
