// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import type { Rule } from "./model.ts";
import {
  ABSORB_BATCH,
  batches,
  redundant,
  stayLine,
  worthAsking,
  type CoveredRule,
} from "./covers.ts";

function rule(
  id: number,
  pattern: string,
  effect: Rule["effect"] = "allow",
): Rule {
  const suffix = pattern.startsWith("*.");
  return {
    id,
    scope: { type: "global" },
    pattern,
    pattern_kind: suffix ? "suffix" : "exact",
    effect,
    expires_at: null,
    created_at: 0,
    created_by: "ui",
    source_pending_id: null,
    enabled: true,
    precedence: 5,
  };
}

const covered = (r: Rule, cover: CoveredRule["cover"]): CoveredRule => ({
  rule: r,
  cover,
});

describe("covered rules", () => {
  const same = covered(rule(1, "a.example.com"), "redundant");
  const nested = covered(rule(2, "*.b.example.com"), "redundant");
  const stays = covered(rule(3, "c.example.com", "deny"), "stays");
  const needed = covered(rule(4, "d.example.com"), "needed");
  const overridden = covered(rule(5, "e.example.com", "deny"), "overridden");

  it("offers to remove only the redundant ones", () => {
    expect(
      redundant([same, stays, nested, needed, overridden]).map((r) => r.id),
    ).toEqual([1, 2]);
  });

  it("asks when something can go or a rule of the other effect is overridden", () => {
    expect(worthAsking([same])).toBe(true);
    expect(worthAsking([overridden])).toBe(true);
    expect(worthAsking([stays, needed])).toBe(false);
    expect(worthAsking([])).toBe(false);
  });

  it("names why each rule stays", () => {
    expect(stayLine(stays)).toBe(
      "c.example.com: stays denied; it ranks above this rule.",
    );
    expect(stayLine(needed)).toBe(
      "d.example.com: kept; removing it would change an answer.",
    );
    expect(stayLine(overridden)).toBe(
      "e.example.com: was denied; this rule ranks above it, so its hosts are now allowed.",
    );
    expect(stayLine(nested)).toBe(
      "*.b.example.com: decides the same way as this rule.",
    );
  });

  it("says an overridden allow now goes the deny way", () => {
    expect(
      stayLine(covered(rule(6, "f.example.com", "allow"), "overridden")),
    ).toBe(
      "f.example.com: was allowed; this rule ranks above it, so its hosts are now denied.",
    );
  });

  it("splits the ids into calls the server takes", () => {
    const ids = Array.from({ length: ABSORB_BATCH + 1 }, (_, i) => i);
    expect(batches(ids).map((b) => b.length)).toEqual([ABSORB_BATCH, 1]);
    expect(batches([])).toEqual([]);
  });
});
