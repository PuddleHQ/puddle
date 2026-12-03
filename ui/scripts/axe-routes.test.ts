// SPDX-License-Identifier: AGPL-3.0-or-later
// Every page under `src/routes` is scanned by axe in some e2e spec (arc42 8.10). A spec "scans" a
// route when it calls `expectNoAxeViolations` or `axeStops` and names the route's path; that is the
// most a static check can know, so it catches a route nobody scans, not a scan that skips a state.
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { type Gate, routesFor } from "../e2e/routes.ts";
import { files, routesOf } from "./page-routes.ts";

const ui = resolve(import.meta.dirname, "..");

/** Routes with no scan yet. A route leaves this list when a spec scans it, and the test says so. */
const NOT_SCANNED_YET: string[] = [];

/** Whether a spec's text names the route: its path, with any `[id]` standing for one segment. */
export function names(route: string, spec: string): boolean {
  const pattern = route
    .split("/")
    .map((s) =>
      s === "[id]" ? "[^/\"'`\\s]+" : s.replace(/[.*+?^${}()|\\]/g, "\\$&"),
    )
    .join("/");
  if (new RegExp(`${pattern}(["'\`#?]|\\s|$)`).test(spec)) return true;
  // A settings page opened through `/settings/${where}` is named by its section, quoted.
  const section = /^\/settings\/([^/]+)$/.exec(route)?.[1];
  return section !== undefined && spec.includes(`"${section}"`);
}

/** A spec that walks `routesFor("gate")` names every address of that gate, though not in its text. */
export function withWalked(spec: string): string {
  const gates = [...spec.matchAll(/routesFor\("(\w+)"\)/g)].map(
    (m) => m[1] as Gate,
  );
  return [spec, ...gates.flatMap((g) => routesFor(g))].join("\n");
}

const scans = files(join(ui, "e2e"))
  .filter((f) => f.endsWith(".spec.ts"))
  .map((f) => readFileSync(f, "utf8"))
  .filter((s) => /expectNoAxeViolations|axeStops/.test(s))
  .map(withWalked);
const routes = routesOf(files(join(ui, "src/routes")));

describe("the axe scan of every route", () => {
  it("finds the routes", () => {
    expect(routes).toContain("/inbox");
    expect(routes).toContain("/settings/git");
    expect(routes).toContain("/workspaces/[id]/terminal");
    expect(routes).not.toContain("/settings/(pages)/git");
  });

  it("has a spec that scans each route, except the ones listed", () => {
    const unscanned = routes.filter((r) => !scans.some((s) => names(r, s)));
    expect(unscanned).toEqual(NOT_SCANNED_YET);
  });

  it("lists only routes that exist", () => {
    for (const r of NOT_SCANNED_YET) expect(routes).toContain(r);
  });

  it("counts the addresses a spec walks through the shared list", () => {
    expect(withWalked('routesFor("wrapping")')).toContain(
      "/workspaces/web-shop/settings/ssh-agent",
    );
    expect(withWalked("no walk")).toBe("no walk");
  });

  it("reads a route's name in a spec", () => {
    expect(names("/inbox", 'goto("/inbox")')).toBe(true);
    expect(names("/inbox", 'goto("/inbox-old")')).toBe(false);
    expect(names("/workspaces/[id]/git", "goto(`/workspaces/${id}/git`)")).toBe(
      true,
    );
    expect(
      names("/workspaces/[id]/git", 'goto("/workspaces/web-shop/git")'),
    ).toBe(true);
    expect(names("/settings/git", 'where: "git"')).toBe(true);
  });
});
