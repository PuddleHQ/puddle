// SPDX-License-Identifier: AGPL-3.0-or-later
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
  killTree,
  mutants,
  mutateStore,
  run,
  runBounded,
  testsFor,
} from "./mutate-store.ts";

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
      "  | { ok: true; decided: Decided }",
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
      join("src/stores", "rules.test.ts"),
      join("src/stores", "rules.svelte.test.ts"),
    ]);
  });
});

describe("killTree", () => {
  it("sends SIGKILL to the process group off Windows", () => {
    const kill = vi.fn();
    const run = vi.fn();
    killTree(4321, "linux", kill, run);
    expect(kill.mock.calls).toEqual([[-4321, "SIGKILL"]]);
    expect(run).not.toHaveBeenCalled();
  });

  it("has taskkill walk the tree on Windows, which has no process groups", () => {
    const kill = vi.fn();
    const run = vi.fn();
    killTree(4321, "win32", kill, run);
    expect(run.mock.calls).toEqual([
      ["taskkill", ["/pid", "4321", "/T", "/F"], { stdio: "ignore" }],
    ]);
    expect(kill).not.toHaveBeenCalled();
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

describe("mutateStore on a signal", () => {
  it("restores the source and exits 130", async () => {
    const dir = mkdtempSync(join(tmpdir(), "mutate-store-"));
    const file = join(dir, "s.ts");
    const source = "const a = true;\n";
    writeFileSync(file, source);
    const exit = vi
      .spyOn(process, "exit")
      .mockImplementation((() => undefined) as never);
    try {
      await mutateStore(file, ["s.test.ts"], 1000, async () => {
        process.emit("SIGINT");
        return 1;
      });
      expect(exit).toHaveBeenCalledWith(130);
    } finally {
      exit.mockRestore();
    }
    expect(readFileSync(file, "utf8")).toBe(source);
  });
});

describe("run", () => {
  const store = () => {
    const dir = mkdtempSync(join(tmpdir(), "mutate-store-"));
    const file = join(dir, "s.svelte.ts");
    writeFileSync(file, "const a = true;\n");
    return { dir, file };
  };
  const quiet = () => vi.spyOn(console, "log").mockImplementation(() => {});

  it("prints usage and exits 2 without a source or with a bad timeout", async () => {
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    expect(await run([])).toBe(2);
    expect(await run(["--timeout", "0", "x.ts"])).toBe(2);
    expect(err).toHaveBeenCalledTimes(2);
    err.mockRestore();
  });

  it("names a store with no test file and skips it", async () => {
    const { file } = store();
    const log = quiet();
    expect(await run([file], async () => 0)).toBe(0);
    expect(log).toHaveBeenCalledWith(`NOTEST ${file}`);
    log.mockRestore();
  });

  it("counts mutants without running tests", async () => {
    const { dir, file } = store();
    writeFileSync(join(dir, "s.test.ts"), "");
    const log = quiet();
    const runTests = vi.fn(async () => 0);
    expect(await run(["--count", file], runTests)).toBe(0);
    expect(log).toHaveBeenCalledWith(`${file} 1 mutants`);
    expect(runTests).not.toHaveBeenCalled();
    log.mockRestore();
  });

  it("exits 1 when a mutant survives and 0 when all are caught", async () => {
    const { dir, file } = store();
    writeFileSync(join(dir, "s.test.ts"), "");
    const log = quiet();
    expect(await run(["--timeout", "5", file], async () => 0)).toBe(1);
    expect(await run([file], async () => 1)).toBe(0);
    log.mockRestore();
  });

  it("runs vitest on the store's tests, one bounded run per mutant", async () => {
    const { dir, file } = store();
    writeFileSync(join(dir, "s.test.ts"), "");
    const log = quiet();
    // A one-second bound ends the real vitest run, whatever it reports; only the launch matters here.
    expect(await run(["--timeout", "1", file])).toBeLessThanOrEqual(1);
    log.mockRestore();
  });
});
