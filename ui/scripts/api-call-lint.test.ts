// SPDX-License-Identifier: AGPL-3.0-or-later
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

// The e2e scripts that read the app's connection file (api.json) call its API. Node's `fetch` pools
// connections, and on Windows it reused one the API had closed after its 10 s idle limit while a
// spawnSync blocked the event loop, so the next call failed with ECONNRESET although the app was
// fine (the soak's 'fetch failed'). Those scripts call the API through apiCall (api-call.mjs), one
// connection per call. A `fetch` to anything else (a debug port, Microsoft's update service) says
// so with `// fetch-ok: <what>` on its line; a page-relative `fetch("/...")` runs in the page.
const E2E = join(__dirname, "../../crates/puddle-app/e2e");

function bareFetches(source: string): string[] {
  if (!source.includes("api.json")) return [];
  return source
    .split("\n")
    .map((text, i) => ({ text, line: i + 1 }))
    .filter(
      ({ text }) =>
        /\bfetch\(/.test(text) &&
        !/\bfetch\(\s*['"`]\//.test(text) &&
        !text.includes("fetch-ok:"),
    )
    .map(({ text, line }) => `${line}: ${text.trim()}`);
}

describe("e2e scripts that call the app's API", () => {
  it("flags a fetch in a script that reads api.json, and lets the marked and page-relative ones through", () => {
    const source = [
      'const conn = JSON.parse(readFileSync(join(dataDir, "api.json")));',
      "const r = await fetch(`${conn.url}/api/health`);",
      "const t = await fetch(`http://127.0.0.1:${port}/json/list`); // fetch-ok: a debug port",
      "const p = await fetch('/vscode-remote-resource');",
    ].join("\n");
    expect(bareFetches(source)).toEqual([
      "2: const r = await fetch(`${conn.url}/api/health`);",
    ]);
    expect(bareFetches("await fetch(url);")).toEqual([]);
  });

  it("has no bare fetch in any of them", () => {
    const found = readdirSync(E2E)
      .filter((name) => name.endsWith(".mjs"))
      .flatMap((name) =>
        bareFetches(readFileSync(join(E2E, name), "utf8")).map(
          (hit) => `${name}:${hit}`,
        ),
      );
    expect(found).toEqual([]);
  });
});
