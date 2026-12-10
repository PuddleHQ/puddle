// SPDX-License-Identifier: AGPL-3.0-or-later
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { findHistoryCopy } from "./copy-history.ts";

const ui = resolve(import.meta.dirname, "..");
const docs = resolve(ui, "../docs");

function walk(dir: string, keep: (path: string) => boolean): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return walk(path, keep);
    return keep(path) ? [path] : [];
  });
}

describe("copy that explains what was", () => {
  it("fails a seeded description of the behaviour before a change", () => {
    const seeded = `<p class="desc"><span>root</span> is what workspaces made before ran as.</p>`;
    expect(findHistoryCopy(seeded).map((f) => f.phrase)).toEqual([
      "workspaces made before",
    ]);
    expect(findHistoryCopy("Puddle no longer does this.")).toHaveLength(1);
    expect(
      findHistoryCopy("Rules used to decide by a hidden order.", true),
    ).toHaveLength(1);
  });

  it("passes state wording and comments", () => {
    expect(findHistoryCopy("That rule set no longer exists.")).toEqual([]);
    expect(findHistoryCopy("`${label} is now the default.`")).toEqual([]);
    expect(findHistoryCopy("// this used to be a list\nconst x = 1;")).toEqual(
      [],
    );
    expect(findHistoryCopy("<!-- previously a dialog -->\n<p>Hi</p>")).toEqual(
      [],
    );
  });

  it("finds none in a UI string, a help text or a user-facing docs page", () => {
    const sources = [
      ...walk(
        join(ui, "src"),
        (p) =>
          /\.(svelte|ts)$/.test(p) && !/\.test\.ts$|schema\.d\.ts$/.test(p),
      ),
      ...walk(docs, (p) => {
        const rel = relative(docs, p);
        return (
          p.endsWith(".md") &&
          !/^(research|adr|architecture)[\\/]/.test(rel) &&
          rel !== "STANDARDS.md"
        );
      }),
    ];
    const bad = sources.flatMap((path) =>
      findHistoryCopy(readFileSync(path, "utf8"), path.endsWith(".md")).map(
        (f) => `${relative(ui, path)}:${f.line} "${f.phrase}": ${f.text}`,
      ),
    );
    expect(bad).toEqual([]);
  });
});
