// SPDX-License-Identifier: AGPL-3.0-or-later
// The "Would this be allowed?" check on the Rules screen: what the rules say now about an
// address from a workspace, and which rule or set decided. Nothing is requested or recorded.
import { api } from "#lib/api/client.ts";
import type { components } from "#lib/api/schema.d.ts";
import { readFailure } from "#lib/stores/read-failure.ts";

export type RuleCheck = components["schemas"]["RuleCheck"];

export type CheckResult =
  { ok: true; check: RuleCheck } | { ok: false; message: string };

export type RunCheck = (
  target: string,
  workspace: string,
) => Promise<CheckResult>;

export const runCheck: RunCheck = async (target, workspace) => {
  try {
    const { data, error, response } = await api.POST("/api/rules/check", {
      body: { target: target.trim(), workspace },
    });
    if (data) return { ok: true, check: data };
    return { ok: false, message: readFailure(error, response) };
  } catch {
    return { ok: false, message: readFailure(undefined) };
  }
};

/** What decided, in words: your rule, a rule in a set you made, or a built-in set. */
export function decidedBy(check: RuleCheck): string {
  const by = check.decided_by;
  if (!by) return "";
  const rule = by.pattern === null ? "" : `the rule ${by.pattern}`;
  if (by.set === null) return `your rule ${by.pattern ?? ""}`.trim();
  if (rule === "") return `the rule set ${by.set}`;
  return `${rule} in the rule set ${by.set}`;
}

/** The answer as one sentence for the page. */
export function verdictLine(check: RuleCheck): string {
  const where =
    check.port === null ? check.host : `${check.host}:${check.port}`;
  if (check.blocked_by) {
    const blocked = `Blocked: ${check.blocked_by.message}.`;
    return check.verdict === "asks"
      ? blocked
      : `${blocked} The rules alone would say: ${rulesLine(check, where)}`;
  }
  return rulesLine(check, where);
}

function rulesLine(check: RuleCheck, where: string): string {
  switch (check.verdict) {
    case "allowed":
      return `Allowed: ${where} is let through by ${decidedBy(check)}.`;
    case "denied":
      return `Denied: ${where} is refused by ${decidedBy(check)}.`;
    default:
      return `Asks: no rule covers ${check.host}, so a request to ${where} would wait in the Inbox.`;
  }
}
