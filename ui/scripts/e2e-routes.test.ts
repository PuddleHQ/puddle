// SPDX-License-Identifier: AGPL-3.0-or-later
// The three e2e gates that walk every page (`narrow`, `wrapping`, `hardening`) share one list,
// `PAGES` in `e2e/routes.ts`. A page under `src/routes` that is not in it, or an entry that points
// at a page that is gone, fails here, so a new page is either walked by every gate or skipped by a
// gate with a written reason.
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { PAGES, routesFor, type Gate } from "../e2e/routes.ts";
import { files, routesOf } from "./page-routes.ts";

const ui = resolve(import.meta.dirname, "..");
const pages = routesOf(files(join(ui, "src/routes")));
const gates: Gate[] = ["narrow", "wrapping", "hardening"];

/** The pattern of `src/routes` an address matches: `[id]` is one segment. */
function matches(pattern: string, path: string): boolean {
  const re = pattern
    .split("/")
    .map((s) =>
      s === "[id]" ? "[^/]+" : s.replace(/[.*+?^${}()|\\]/g, "\\$&"),
    )
    .join("/");
  return new RegExp(`^${re}$`).test(path);
}

describe("the shared e2e page list", () => {
  it("finds the pages", () => {
    expect(pages).toContain("/workspaces/[id]/settings/ssh-agent");
    expect(pages).toContain("/settings/git");
  });

  it("has an entry for every page under src/routes, and no other", () => {
    expect(Object.keys(PAGES).sort()).toEqual(pages);
  });

  it("opens each page at an address that belongs to it", () => {
    for (const [pattern, page] of Object.entries(PAGES))
      expect(matches(pattern, page.path), `${pattern} -> ${page.path}`).toBe(
        true,
      );
  });

  it("gives every skip a reason", () => {
    for (const [pattern, page] of Object.entries(PAGES))
      for (const [gate, reason] of Object.entries(page.skip ?? {})) {
        expect(gates, `${pattern} skips unknown gate ${gate}`).toContain(gate);
        expect(reason.length, `${pattern} (${gate})`).toBeGreaterThan(10);
      }
  });

  it("gives each gate every page it does not skip", () => {
    for (const gate of gates) {
      const walked = routesFor(gate);
      const skipped = Object.values(PAGES).filter((p) => p.skip?.[gate]);
      expect(walked.length + skipped.length).toBe(pages.length);
      expect(new Set(walked).size).toBe(walked.length);
    }
    expect(routesFor("wrapping")).toContain(
      "/workspaces/web-shop/settings/ssh-agent",
    );
    expect(routesFor("narrow")).toContain("/workspaces/web-shop/terminal");
    expect(routesFor("hardening")).not.toContain(
      "/workspaces/web-shop/terminal",
    );
  });
});
