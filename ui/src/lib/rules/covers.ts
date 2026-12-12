// SPDX-License-Identifier: AGPL-3.0-or-later
// The rules a new or edited rule covers (R-72): which ones it can remove, and how to name the
// ones that stay.
import type { components } from "#lib/api/schema.d.ts";
import type { Rule } from "./model.ts";
import { patternLabel } from "./pattern.ts";

export type CoveredRule = components["schemas"]["CoveredRule"];

/** The most ids one absorb call takes (the server's limit). */
export const ABSORB_BATCH = 64;

/** Covered rules that decide the same way as the rule: removing them changes no answer. */
export function redundant(covers: readonly CoveredRule[]): Rule[] {
  return covers.filter((c) => c.cover === "redundant").map((c) => c.rule);
}

/**
 * Whether to ask after a save: something can be removed, or the rule now overrides a rule of the
 * other effect. Rules that only stay are named when the dialog opens for another reason.
 */
export function worthAsking(covers: readonly CoveredRule[]): boolean {
  return covers.some(
    (c) => c.cover === "redundant" || c.cover === "overridden",
  );
}

const PAST = { allow: "allowed", deny: "denied" } as const;

/** One line for a covered rule that stays, in the words of the dialog. */
export function stayLine(covered: CoveredRule): string {
  const name = patternLabel(covered.rule);
  const effect = PAST[covered.rule.effect];
  switch (covered.cover) {
    case "overridden":
      return `${name}: was ${effect}; this rule ranks above it, so its hosts are now ${PAST[covered.rule.effect === "allow" ? "deny" : "allow"]}.`;
    case "stays":
      return `${name}: stays ${effect}; it ranks above this rule.`;
    case "needed":
      return `${name}: kept; removing it would change an answer.`;
    case "redundant":
      return `${name}: decides the same way as this rule.`;
  }
}

/** `ids` in calls of at most {@link ABSORB_BATCH}. */
export function batches(ids: readonly number[]): number[][] {
  const out: number[][] = [];
  for (let at = 0; at < ids.length; at += ABSORB_BATCH) {
    out.push(ids.slice(at, at + ABSORB_BATCH));
  }
  return out;
}
