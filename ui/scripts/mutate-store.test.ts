// SPDX-License-Identifier: AGPL-3.0-or-later
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { mutants, mutateStore, runBounded, testsFor } from "./mutate-store.ts";

describe("mutants", () => {
  it("flips an operator or a boolean, one mutant per rule per line", () => {
    const list = mutants("if (a === b && ready) {\n  x = true;\n}\n");
    expect(list.map((m) => [m.line, m.what, m.text])).toEqual([
      [0, "===->!==", "if (a !== b && ready) {"],
      [0, "&&->||", "if (a === b || ready) {"],
      [1, "true->false", "  x = false;"],
    ]);
  });

  it("deletes a store statement and keeps the indent", () => {
    const list = mutants(
      "  this.#ticket++;\n  this.status = next;\n  const x = 1;\n",
    );
    expect(list.map((m) => [m.line, m.what, m.text])).toEqual([
      [0, "delete", "  /*deleted*/;"],
      [1, "delete", "  /*deleted*/;"],
    ]);
  });

  it("leaves comments, imports and types alone", () => {
    const source = [
      "// a === b",
      " * true",
      'import { x } from "y"; // true',
      "type T = a && b;",
      "export type U = true;",
    ].join("\n");
    expect(mutants(source)).toEqual([]);
  });
});

describe("testsFor", () => {
  it("takes the test files that start with the store's name", () => {
    const siblings = [
      "rules.test.ts",
      "rules.svelte.test.ts",
      "rules.svelte.ts",
      "rule-sets.test.ts",
      "request-rules.test.ts",
    ];
    expect(testsFor("src/stores/rules.svelte.ts", siblings)).toEqual([
      "src/stores/rules.test.ts",
      "src/stores/rules.svelte.test.ts",
    ]);
  });
});

describe("runBounded", () => {
  it("returns the exit code of a command that ends", async () => {
    expect(await runBounded("node", ["-e", "process.exit(3)"], 10_000)).toBe(3);
  });

  it("kills a command that outlives the timeout, children included", async () => {
    const dir = mkdtempSync(join(tmpdir(), "mutate-store-"));
    const pidFile = join(dir, "grandchild.pid");
    const grandchild = `require("fs").writeFileSync(${JSON.stringify(pidFile)}, String(process.pid)); setInterval(() => {}, 1000)`;
    const parent = `require("child_process").spawn("node", ["-e", ${JSON.stringify(grandchild)}], { stdio: "ignore" }); setInterval(() => {}, 1000)`;
    expect(await runBounded("node", ["-e", parent], 1500)).toBe("timeout");
    const pid = Number(readFileSync(pidFile, "utf8"));
    await expect
      .poll(() => {
        try {
          process.kill(pid, 0);
          return "alive";
        } catch {
          return "gone";
        }
      })
      .toBe("gone");
  });

  it("reports a command that cannot start as a failure", async () => {
    expect(await runBounded("no-such-command-here", [], 10_000)).toBe(1);
  });
});

describe("mutateStore", () => {
  it("reports the mutants the tests pass, and restores the source", async () => {
    const dir = mkdtempSync(join(tmpdir(), "mutate-store-"));
    const file = join(dir, "s.ts");
    const source = "const a = true;\nconst b = false;\n";
    writeFileSync(file, source);
    const seen: string[] = [];
    const report = await mutateStore(
      file,
      ["s.test.ts"],
      1000,
      async () => {
        const now = readFileSync(file, "utf8");
        seen.push(now);
        // The tests notice the first mutant only.
        return now.startsWith("const a = false") ? 1 : 0;
      },
      () => {},
    );
    expect(seen).toEqual([
      "const a = false;\nconst b = false;\n",
      "const a = true;\nconst b = true;\n",
    ]);
    expect(report.total).toBe(2);
    expect(report.survivors).toEqual([
      `SURVIVED ${file}:2 false->true | const b = false;`,
    ]);
    expect(readFileSync(file, "utf8")).toBe(source);
  });
});
