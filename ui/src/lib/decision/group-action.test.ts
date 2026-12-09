// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { request } from "#lib/testing/fake-inbox.ts";
import type { Group, Row } from "#lib/stores/pending.svelte.ts";
import {
  joinProviderGroups,
  planDetail,
  planGroupAction,
  planLabels,
} from "./group-action.ts";

let next = 1;
const row = (
  host: string,
  domain: string,
  over: Parameters<typeof request>[1] = {},
): Row => ({ request: request(next++, { host, ...over }), domain });

describe("planGroupAction", () => {
  it("makes one suffix rule at the shared parent below the registrable domain", () => {
    const rows = Array.from({ length: 5 }, (_, i) =>
      row(`${i}vsblobprodcus${i}.vsblob.vsassets.io`, "vsassets.io"),
    );
    const plan = planGroupAction("allow", rows);
    expect(planLabels(plan)).toEqual(["*.vsblob.vsassets.io (5 waiting)"]);
    expect(plan.steps[0]).toMatchObject({ parent: ".vsblob.vsassets.io" });
    expect(plan.count).toBe(5);
  });

  it("never offers the registrable domain's own suffix: hosts directly under it get exact rules", () => {
    const rows = [
      row("a.example.com", "example.com"),
      row("b.example.com", "example.com"),
    ];
    const plan = planGroupAction("deny", rows);
    expect(planLabels(plan)).toEqual(["a.example.com", "b.example.com"]);
    expect(plan.steps.every((s) => s.parent === null)).toBe(true);
  });

  it("splits the group: the shard cluster is a suffix, the stragglers are exact", () => {
    const rows = [
      row("1.vsblob.vsassets.io", "vsassets.io"),
      row("2.vsblob.vsassets.io", "vsassets.io"),
      row("pkgs.vsassets.io", "vsassets.io"),
      row("cdn.vsassets.io", "vsassets.io"),
    ];
    expect(planLabels(planGroupAction("allow", rows))).toEqual([
      "*.vsblob.vsassets.io (2 waiting)",
      "pkgs.vsassets.io",
      "cdn.vsassets.io",
    ]);
  });

  it("keeps workspaces apart: a rule is made per workspace", () => {
    const rows = [
      row("1.s.example.com", "example.com", { workspace: "a" as never }),
      row("2.s.example.com", "example.com", { workspace: "b" as never }),
    ];
    const plan = planGroupAction("allow", rows);
    expect(plan.steps.map((s) => [s.workspace, s.label])).toEqual([
      ["a", "1.s.example.com"],
      ["b", "2.s.example.com"],
    ]);
  });

  it("makes exact rules for IP literals and exact-only rows, and one rule for a host on two ports", () => {
    const rows = [
      row("10.0.0.1", "10.0.0.1"),
      row("1.s.example.com", "example.com", { exact_only: true }),
      row("2.s.example.com", "example.com", { exact_only: true }),
      row("a.example.com", "example.com", { port: 443 }),
      row("a.example.com", "example.com", { port: 8443 }),
    ];
    const plan = planGroupAction("allow", rows);
    expect(planLabels(plan)).toEqual([
      "10.0.0.1",
      "1.s.example.com",
      "2.s.example.com",
      "a.example.com",
    ]);
    expect(plan.steps[3]?.rowIds).toHaveLength(2);
    expect(plan.count).toBe(5);
  });

  it("makes an exact rule for a host without a dot", () => {
    const plan = planGroupAction("allow", [row("intranet", "intranet")]);
    expect(planLabels(plan)).toEqual(["intranet"]);
  });

  it("leaves out an allow that is blocked, and says so, but a deny covers it", () => {
    const rows = [
      row("a.example.com", "example.com"),
      row("b.example.com", "example.com", { blocked_by: "private" as never }),
    ];
    const blocked = (r: Row) => r.request.blocked_by;
    const allow = planGroupAction("allow", rows, blocked);
    expect(planLabels(allow)).toEqual(["a.example.com"]);
    expect(allow.skipped).toBe(1);
    expect(planDetail(allow)).toContain("1 request stays waiting");
    expect(planGroupAction("deny", rows, blocked).count).toBe(2);
  });

  it("names a dozen rules and counts the rest", () => {
    const rows = Array.from({ length: 20 }, (_, i) =>
      row(`h${i}.example.com`, "example.com"),
    );
    const detail = planDetail(planGroupAction("allow", rows));
    expect(detail).toContain("h11.example.com, and 8 more.");
    expect(detail).not.toContain("h12.example.com");
  });
});

describe("joinProviderGroups", () => {
  const single = (host: string): Group => ({
    domain: host,
    rows: [row(host, host)],
  });

  it("joins storage accounts of one provider suffix into one group of exact hosts", () => {
    const groups = [
      single("a1.blob.core.windows.net"),
      { domain: "example.com", rows: [row("x.example.com", "example.com")] },
      single("a2.blob.core.windows.net"),
      single("a3.blob.core.windows.net"),
    ];
    const joined = joinProviderGroups(groups);
    expect(joined.map((g) => [g.domain, g.rows.length])).toEqual([
      ["blob.core.windows.net", 3],
      ["example.com", 1],
    ]);
    const plan = planGroupAction("allow", joined[0]!.rows);
    expect(plan.steps.every((s) => s.parent === null)).toBe(true);
    expect(plan.steps).toHaveLength(3);
  });

  it("does not join a lone account, short suffixes or IP literals", () => {
    const groups = [
      single("a.blob.core.windows.net"),
      single("example.com"),
      single("other.com"),
      single("alice.github.io"),
      single("bob.github.io"),
      single("10.0.0.1"),
      single("10.0.0.2"),
    ];
    expect(joinProviderGroups(groups)).toEqual(groups);
    const dotless = [single("intranet"), single("printer")];
    expect(joinProviderGroups(dotless)).toEqual(dotless);
  });
});
