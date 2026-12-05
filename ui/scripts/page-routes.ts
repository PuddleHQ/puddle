// SPDX-License-Identifier: AGPL-3.0-or-later
// The pages under `src/routes`, read from the file tree: what the route-coverage tests compare a
// list of pages against.
import { readdirSync } from "node:fs";
import { join, relative, resolve } from "node:path";

const ui = resolve(import.meta.dirname, "..");

export function files(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? files(join(dir, e.name)) : [join(dir, e.name)],
  );
}

/** `src/routes/settings/(pages)/git/+page.svelte` is the route `/settings/git`. */
export function routesOf(paths: string[]): string[] {
  return paths
    .map((p) => relative(join(ui, "src/routes"), p).replaceAll("\\", "/"))
    .filter((p) => p === "+page.svelte" || p.endsWith("/+page.svelte"))
    .map((p) => "/" + p.replace(/\+page\.svelte$/, "").replace(/\/$/, ""))
    .map((p) => p.replace(/\/\([^/)]*\)/g, ""))
    .map((p) => (p === "/" ? p : p.replace(/\/$/, "")))
    .sort();
}
