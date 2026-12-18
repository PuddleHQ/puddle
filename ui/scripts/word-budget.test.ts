// SPDX-License-Identifier: AGPL-3.0-or-later
// The word budget gate (`e2e/word-budget.spec.ts`) decides with `e2e/word-budget.ts`; these tests
// cover the decision without a browser, and that the committed file lists exactly the pages of the app.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { PAGES } from "../e2e/routes.ts";
import { limitFor, staleEntries, verdict } from "../e2e/word-budget.ts";

const budgets: Record<string, number> = JSON.parse(
  readFileSync(resolve(import.meta.dirname, "../e2e/word-budget.json"), "utf8"),
);

describe("word budget verdict", () => {
  it("passes a page at its budget", () => {
    expect(verdict("/rules", 100, { "/rules": 100 })).toBeUndefined();
  });

  it("allows the larger of 10 percent and 5 words above a budget of 10", () => {
    expect(limitFor(20)).toBe(25);
    expect(limitFor(200)).toBe(220);
    expect(verdict("/rules", 220, { "/rules": 200 })).toBeUndefined();
    expect(verdict("/rules", 25, { "/rules": 20 })).toBeUndefined();
  });

  it("allows a near-empty page 2 words, and a 0-word page none", () => {
    expect(limitFor(10)).toBe(12);
    expect(limitFor(11)).toBe(16);
    expect(limitFor(0)).toBe(0);
    expect(verdict("/welcome", 3, { "/welcome": 0 })).toContain("/welcome");
    expect(verdict("/welcome", 0, { "/welcome": 0 })).toBeUndefined();
    expect(verdict("/identities", 12, { "/identities": 10 })).toBeUndefined();
    expect(verdict("/identities", 13, { "/identities": 10 })).toContain("13");
  });

  it("fails a page over its budget, naming the page, both numbers and the copy rules", () => {
    const message = verdict("/rules", 221, { "/rules": 200 });
    expect(message).toContain("/rules");
    expect(message).toContain("221");
    expect(message).toContain("200");
    expect(message).toContain("docs/ui-copy.md");
  });

  it("fails a page with no entry", () => {
    const message = verdict("/new-page", 3, { "/rules": 200 });
    expect(message).toContain("/new-page");
    expect(message).toContain("word-budget.json");
  });

  it("reports an entry whose page is gone", () => {
    expect(staleEntries(["/rules"], { "/rules": 1, "/gone": 2 })).toEqual([
      "/gone",
    ]);
  });
});

describe("the committed word-budget.json", () => {
  it("has an entry for every page of the app, and no other", () => {
    expect(Object.keys(budgets).sort()).toEqual(Object.keys(PAGES).sort());
  });

  it("holds whole numbers", () => {
    for (const [page, n] of Object.entries(budgets))
      expect(Number.isInteger(n) && n >= 0, page).toBe(true);
  });
});
