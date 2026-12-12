// SPDX-License-Identifier: AGPL-3.0-or-later
// A stand-in for the API's rules endpoints, for unit and component tests, in the shape
// openapi-fetch returns them. Not shipped (tests import it).
import type { components } from "#lib/api/schema.d.ts";
import { copy } from "./copy.ts";

export type Rule = components["schemas"]["Rule"];
type CoveredRule = components["schemas"]["CoveredRule"];

export function rule(id: number, over: Partial<Rule> = {}): Rule {
  return {
    id,
    scope: { type: "global" },
    pattern: `h${id}.example.com`,
    pattern_kind: "exact",
    effect: "allow",
    expires_at: null,
    created_at: 1_000_000 + id,
    created_by: "ui",
    source_pending_id: null,
    enabled: true,
    precedence: 5,
    ...over,
  };
}

export class FakeRules {
  rules: Rule[] = [];
  calls: string[] = [];
  bodies: unknown[] = [];
  down = false;
  /** Refuse the next write with this status and message. */
  refuse: { status: number; message: string } | null = null;
  /** Refuse a write that lacks `confirm_provider_suffix: true`, naming that field. */
  requireProviderConfirm = false;
  /** What `GET /api/rules/{id}/covers` answers, by rule id; none listed is an empty list. */
  covers = new Map<number, CoveredRule[]>();
  /** What a rule `covers` does not list answers. */
  coversOfAny: CoveredRule[] = [];
  /** Hold every write until this promise settles, to see a screen while a call is out. */
  hold: Promise<void> | null = null;
  #id = 500;

  /** The id the next created rule gets. */
  get nextId(): number {
    return this.#id;
  }

  private unconfirmed(body: Record<string, unknown>) {
    return (
      this.requireProviderConfirm && body["confirm_provider_suffix"] !== true
    );
  }

  private reply(status: number, data?: unknown, field?: string) {
    const response = { status, ok: status < 400 } as Response;
    if (status < 400) return { data: copy(data), response };
    const refusal = this.refuse;
    this.refuse = null;
    return {
      error: {
        error: status === 422 ? "invalid" : "internal",
        message: refusal?.message ?? "refused",
        ...(field ? { field } : {}),
      },
      response,
    };
  }

  GET = async (path: string, init?: { params: { path: { id: number } } }) => {
    this.calls.push(`GET ${path}`);
    if (this.down) throw new TypeError("down");
    if (path === "/api/rules/{id}/covers") {
      return this.reply(200, {
        covers: this.covers.get(init?.params.path.id ?? 0) ?? this.coversOfAny,
      });
    }
    return this.reply(200, { rules: this.rules });
  };

  POST = async (
    path: string,
    init: {
      params?: { path: { id: number } };
      body: Record<string, unknown>;
    },
  ) => {
    this.calls.push(`POST ${path}`);
    this.bodies.push(init.body);
    if (this.hold) await this.hold;
    if (this.down) throw new TypeError("down");
    if (this.refuse) return this.reply(this.refuse.status);
    if (path === "/api/rules/{id}/absorb") {
      const ids = init.body["ids"] as number[];
      const removed = this.rules.filter((r) => ids.includes(r.id));
      this.rules = this.rules.filter((r) => !ids.includes(r.id));
      const by = this.rules.find((r) => r.id === init.params?.path.id);
      return this.reply(200, { rule: by, removed });
    }
    if (this.unconfirmed(init.body)) {
      return this.reply(422, undefined, "confirm_provider_suffix");
    }
    const pattern = String(init.body["pattern"]).replace(/^\*/, "");
    const created = rule(this.#id++, {
      pattern,
      pattern_kind: pattern.startsWith(".") ? "suffix" : "exact",
      effect: init.body["effect"] as Rule["effect"],
      scope: init.body["scope"] as Rule["scope"],
      expires_at: (init.body["expires_at"] as number | null) ?? null,
    });
    this.rules.push(created);
    return this.reply(201, created);
  };

  PUT = async (
    path: string,
    init: { params: { path: { id: number } }; body: Record<string, unknown> },
  ) => {
    this.calls.push(`PUT ${path}`);
    this.bodies.push(init.body);
    if (this.hold) await this.hold;
    if (this.down) throw new TypeError("down");
    if (this.refuse) return this.reply(this.refuse.status);
    if (path === "/api/rules/{id}" && this.unconfirmed(init.body)) {
      return this.reply(422, undefined, "confirm_provider_suffix");
    }
    const found = this.rules.find((r) => r.id === init.params.path.id);
    if (!found) return this.reply(404);
    if (path.endsWith("/enabled")) {
      found.enabled = init.body["enabled"] as boolean;
    } else if (path === "/api/rules/{id}") {
      const pattern = String(init.body["pattern"]).replace(/^\*/, "");
      found.pattern = pattern;
      found.pattern_kind = pattern.startsWith(".") ? "suffix" : "exact";
      found.effect = init.body["effect"] as Rule["effect"];
      found.scope = init.body["scope"] as Rule["scope"];
      found.expires_at = init.body["expires_at"] as number | null;
      found.precedence =
        (init.body["precedence"] as number | undefined) ?? found.precedence;
    } else {
      found.expires_at = init.body["expires_at"] as number | null;
    }
    return this.reply(200, { ...found });
  };

  DELETE = async (path: string, init: { params: { path: { id: number } } }) => {
    this.calls.push(`DELETE ${path}`);
    if (this.down) throw new TypeError("down");
    if (this.refuse) return this.reply(this.refuse.status);
    const id = init.params.path.id;
    const known = this.rules.some((r) => r.id === id);
    this.rules = this.rules.filter((r) => r.id !== id);
    return known ? this.reply(200, {}) : this.reply(404);
  };
}
