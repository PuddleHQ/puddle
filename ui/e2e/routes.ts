// SPDX-License-Identifier: AGPL-3.0-or-later
// The pages of the app, once, for every gate that walks them (`narrow`, `wrapping`, `hardening`).
// Each key is a page under `src/routes` as `scripts/e2e-routes.test.ts` reads it (`[id]` stays, the
// `(pages)` group is dropped); `scripts/e2e-routes.test.ts` fails when a page is missing here or a
// skip names a page that no longer exists. A gate that does not drive a page says why in `skip`.
import type { Locator } from "@playwright/test";

export type Gate = "narrow" | "wrapping" | "hardening";

export interface PageEntry {
  /** The address a gate opens: `[id]` is the seeded workspace `web-shop`, the identity is `1`. */
  readonly path: string;
  /**
   * What only the loaded page shows, searched inside `#main`. Left out for a page with no data of
   * its own; every page that fetches also shows "Loading" until it has, and `contentShown` waits
   * for that to go.
   */
  readonly content?: (main: Locator) => Locator;
  /** The fixture scenario with the data the page shows; `lived-in` when left out. */
  readonly scenario?: string;
  /** The gates that skip this page, each with the reason. */
  readonly skip?: Readonly<Partial<Record<Gate, string>>>;
}

const NOT_DRIVEN =
  "no gate drove this page when the lists were merged (SV-26); add it once a run shows it passes";
const everyGate = {
  narrow: NOT_DRIVEN,
  wrapping: NOT_DRIVEN,
  hardening: NOT_DRIVEN,
};
const notTerminal = {
  wrapping: NOT_DRIVEN,
  hardening: NOT_DRIVEN,
};

const W = "/workspaces/web-shop";

export const PAGES: Readonly<Record<string, PageEntry>> = {
  "/activity": { path: "/activity" },
  "/admin": { path: "/admin", skip: everyGate },
  "/identities": {
    path: "/identities",
    content: (main) => main.locator("table.rows, section.empty"),
  },
  "/identities/[id]": {
    path: "/identities/1",
    scenario: "git-identities",
    content: (main) => main.locator("section[aria-labelledby=author]"),
  },
  "/inbox": { path: "/inbox", content: (main) => main.locator("h2") },
  "/invite": { path: "/invite", skip: everyGate },
  "/rules": {
    path: "/rules",
    content: (main) => main.locator("form[aria-label='Filter rules']"),
  },
  "/settings": { path: "/settings" },
  "/settings/app-errors": { path: "/settings/app-errors" },
  "/settings/appearance": { path: "/settings/appearance" },
  "/settings/credentials": { path: "/settings/credentials" },
  "/settings/editor": { path: "/settings/editor" },
  "/settings/editor-server": { path: "/settings/editor-server" },
  "/settings/environment": { path: "/settings/environment" },
  "/settings/git": { path: "/settings/git" },
  "/settings/network": { path: "/settings/network" },
  "/settings/network-health": { path: "/settings/network-health" },
  "/settings/notifications": { path: "/settings/notifications" },
  "/settings/this-computer": { path: "/settings/this-computer" },
  "/settings/workspaces": { path: "/settings/workspaces" },
  "/welcome": { path: "/welcome" },
  "/welcome/certificates": { path: "/welcome/certificates" },
  "/welcome/check": { path: "/welcome/check" },
  "/welcome/connect": { path: "/welcome/connect" },
  "/welcome/done": { path: "/welcome/done" },
  "/welcome/import": { path: "/welcome/import", skip: everyGate },
  "/welcome/interception": { path: "/welcome/interception" },
  "/welcome/look": { path: "/welcome/look" },
  "/workspaces": {
    path: "/workspaces",
    content: (main) => main.locator("ul[aria-label='Workspaces'] li"),
  },
  "/workspaces/[id]": {
    path: W,
    content: (main) => main.getByRole("heading", { name: "Recent requests" }),
  },
  "/workspaces/[id]/git": { path: `${W}/git` },
  "/workspaces/[id]/network": { path: `${W}/network` },
  "/workspaces/[id]/settings": {
    path: `${W}/settings`,
    content: (main) => main.locator("table[aria-label^='Settings of']"),
  },
  "/workspaces/[id]/settings/credentials": {
    path: `${W}/settings/credentials`,
    content: (main) => main.locator("table[aria-label^='Settings of']"),
  },
  "/workspaces/[id]/settings/editor": {
    path: `${W}/settings/editor`,
    content: (main) => main.locator("table[aria-label^='Settings of']"),
  },
  "/workspaces/[id]/settings/environment": {
    path: `${W}/settings/environment`,
  },
  "/workspaces/[id]/settings/ports": { path: `${W}/settings/ports` },
  "/workspaces/[id]/settings/shell-init": {
    path: `${W}/settings/shell-init`,
  },
  "/workspaces/[id]/settings/ssh-agent": {
    path: `${W}/settings/ssh-agent`,
  },
  "/workspaces/[id]/terminal": {
    path: `${W}/terminal`,
    skip: notTerminal,
  },
  "/workspaces/new": { path: "/workspaces/new", skip: everyGate },
};

/** The addresses a gate opens, in the order of `PAGES`. */
export function routesFor(gate: Gate): string[] {
  return Object.values(PAGES)
    .filter((p) => p.skip?.[gate] === undefined)
    .map((p) => p.path);
}

/** The page whose address is `path`. */
export function pageAt(path: string): PageEntry {
  const page = Object.values(PAGES).find((p) => p.path === path);
  if (!page) throw new Error(`${path} is not in PAGES (e2e/routes.ts)`);
  return page;
}
