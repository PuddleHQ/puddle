// SPDX-License-Identifier: AGPL-3.0-or-later
// A stand-in for `GET /api/audit` and `GET /api/workspaces`, for unit and component tests, in the
// shape openapi-fetch returns them. It filters and pages like the API does. Not shipped (tests
// import it).
import type { components } from "#lib/api/schema.d.ts";
import type { AuditEntry, AuditRecord } from "#lib/audit/model.ts";
import { copy } from "./copy.ts";

type Connection = Extract<AuditRecord, { type: "connection" }>;

/** A connection record; `id` and `ts` rise together. */
export function connection(
  id: number,
  over: Partial<Connection> = {},
): AuditEntry {
  return {
    id,
    workspace_name: null,
    record: {
      type: "connection",
      ts: 1_000_000 + id * 1000,
      workspace_id: "demo",
      origin: "workspace",
      host: `h${id}.example.com`,
      port: 443,
      decision: "allow",
      outcome: null,
      reason: "rule",
      rule_id: 1,
      request_rule: null,
      rule_set: null,
      pending_id: null,
      binding_id: null,
      bytes_up: 0,
      bytes_down: 0,
      count: null,
      injected: false,
      unswapped_stand_ins: [],
      scrubbed_stand_ins: [],
      foreign_credentials: [],
      answer_credentials: [],
      refused_address: null,
      refused_reason: null,
      category: null,
      signal: null,
      protocol: null,
      method: null,
      path: null,
      git_operation: null,
      path_truncated: false,
      resolved_ip: null,
      upstream: null,
      ...over,
    },
  };
}

function hostOf(record: AuditRecord): string {
  if (record.type === "connection") return record.host ?? "";
  if ("pending" in record) return record.pending.host;
  if ("rule" in record) {
    return "pattern" in record.rule ? record.rule.pattern : record.rule.host;
  }
  return "";
}

/** What the server's search box matches: host (a rule's pattern), method, path, reason. */
function searchTextOf(record: AuditRecord): string {
  const parts =
    record.type === "connection"
      ? [record.host, record.method, record.path, record.reason]
      : record.type === "request_rule_created" ||
          record.type === "request_rule_deleted"
        ? [record.rule.host, record.rule.path]
        : [hostOf(record)];
  return parts.filter(Boolean).join("\n").toLowerCase();
}

function workspaceOf(record: AuditRecord): string | null {
  if (record.type === "connection") return record.workspace_id;
  if (record.type === "pending_suppressed") return record.workspace_id;
  if ("pending" in record) return record.pending.workspace_id;
  if ("rule" in record) return record.rule.workspace_id;
  return null;
}

function outcomeOf(record: AuditRecord): string | null {
  if (record.type === "connection") return record.decision;
  if (record.type === "pending_created") return "pending";
  return null;
}

export interface AuditQuery {
  workspace?: string;
  type?: string;
  outcome?: string;
  category?: string;
  q?: string;
  from?: number;
  to?: number;
  before?: number;
  after?: number;
  limit?: number;
}

export class FakeAudit {
  /** Oldest first, ids ascending. */
  entries: AuditEntry[] = [];
  workspaces: string[] = [];
  /** The queries of every audit read, in order. */
  queries: AuditQuery[] = [];
  down = false;
  /** Answer the next audit read with this status. */
  failNext: number | null = null;
  /** Audit reads wait for this before they answer. */
  gate: Promise<void> | null = null;
  /**
   * Newest-first reads (the page) answer at most this many rows, however many the query asks for;
   * reads by cursor (the export) keep their size. Lets a test hold a long log without drawing it.
   */
  pageRows: number | null = null;

  private reply(status: number, data?: unknown) {
    const response = { status, ok: status < 400 } as Response;
    return status < 400
      ? { data: copy(data), response }
      : { error: { error: "internal", message: "refused" }, response };
  }

  GET = async (
    path: string,
    init?: { params?: { query?: AuditQuery } },
  ): Promise<unknown> => {
    if (this.down) throw new TypeError("down");
    if (path === "/api/workspaces") {
      return this.reply(200, {
        workspaces: this.workspaces.map((name) => ({
          name,
          id: "w-" + name,
        })),
      } satisfies {
        workspaces: Partial<components["schemas"]["Workspace"]>[];
      });
    }
    const query = init?.params?.query ?? {};
    this.queries.push(query);
    await this.gate;
    if (this.failNext !== null) {
      const status = this.failNext;
      this.failNext = null;
      return this.reply(status);
    }
    const limit = Math.min(query.limit ?? 100, 500);
    const matches = this.entries.filter(
      ({ record }) =>
        (query.workspace === undefined ||
          workspaceOf(record) === query.workspace) &&
        (query.type === undefined || record.type === query.type) &&
        (query.outcome === undefined || outcomeOf(record) === query.outcome) &&
        (query.category === undefined ||
          (record.type === "connection" &&
            record.category === query.category)) &&
        (query.q === undefined ||
          searchTextOf(record).includes(query.q.toLowerCase())) &&
        (query.from === undefined || record.ts >= query.from) &&
        (query.to === undefined || record.ts < query.to),
    );
    if (query.after !== undefined) {
      const entries = matches
        .filter((e) => e.id > (query.after as number))
        .slice(0, limit);
      return this.reply(200, {
        entries,
        next_after: entries.at(-1)?.id ?? query.after,
        next_before: null,
      });
    }
    const older =
      query.before === undefined
        ? matches
        : matches.filter((e) => e.id < (query.before as number));
    const shown = Math.min(limit, this.pageRows ?? limit);
    const entries = older.slice(-shown).reverse();
    const full = older.length > shown;
    return this.reply(200, {
      entries,
      next_after: matches.at(-1)?.id ?? 0,
      next_before: full ? (entries.at(-1)?.id ?? null) : null,
    });
  };
}
