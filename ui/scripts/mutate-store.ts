// SPDX-License-Identifier: AGPL-3.0-or-later
// A mutation check for one store: flip an operator or a boolean, or delete a statement, in the
// store's source, run only that store's test files, and report each mutant the tests still pass
// (a survivor is a line no test depends on). Run on demand, one store at a time:
//
//   node scripts/mutate-store.ts [--timeout seconds] [--count] <store source file>...
//
//   node scripts/mutate-store.ts src/lib/stores/rules.svelte.ts
//
// The first version ran 38 stores in 55 minutes: three stores have a poll, a
// mutant of its guard loops, and the 120 s timeout killed vitest but not the node worker under it,
// which stayed behind. Here every vitest run starts its own process group, the whole group is
// killed at the timeout (default 20 s), and a timeout counts as a killed mutant (the tests did
// notice). The source is restored after each mutant, on an error and on SIGINT or SIGTERM.
// Prints `SURVIVED file:line operator | line` per survivor and a summary; exit 1 when any survived.
// Does not mutate strings, numbers, `await` or early returns, so a gap those would show is not found.
import { spawn, spawnSync } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

export interface Mutant {
  /** Zero-based line index. */
  line: number;
  text: string;
  what: string;
}

const FLIPS: [RegExp, string][] = [
  [/===/, "!=="],
  [/!==/, "==="],
  [/&&/, "||"],
  [/\|\|/, "&&"],
  [/ > /, " >= "],
  [/ < /, " <= "],
  [/\btrue\b/, "false"],
  [/\bfalse\b/, "true"],
];

// A statement a store may lose without the file failing to compile: an assignment to a field, a
// counter step, or a call of one of its own methods.
const DELETABLE =
  /^(this\.[#\w.[\]]+ = [^;{]+;|this\.[#\w]+\+\+;|\+\+this\.[#\w]+;|this\.#\w+\(.*\);|await this\.[#\w.]+\(.*\);)$/;

// A line that starts with `| ` is a member of a type union: types are erased, so flipping a `true`
// or `false` in it can never change a test result.
const SKIPPED = /^(\/\/|\*|\/\*|import |export type |type |\| )/;

export function mutants(source: string): Mutant[] {
  const lines = source.split("\n");
  const out: Mutant[] = [];
  lines.forEach((line, i) => {
    const code = line.trim();
    if (SKIPPED.test(code)) return;
    for (const [pattern, to] of FLIPS) {
      const hit = pattern.exec(line);
      if (!hit) continue;
      out.push({
        line: i,
        text:
          line.slice(0, hit.index) + to + line.slice(hit.index + hit[0].length),
        what: `${hit[0].trim()}->${to.trim()}`,
      });
    }
    if (DELETABLE.test(code)) {
      const indent = line.slice(0, line.length - line.trimStart().length);
      out.push({ line: i, text: `${indent}/*deleted*/;`, what: "delete" });
    }
  });
  return out;
}

/** The test files of a store: `rules.svelte.ts` is covered by `rules.test.ts` and `rules.svelte.test.ts`. */
export function testsFor(source: string, siblings: string[]): string[] {
  const stem = basename(source).replace(/\.svelte\.ts$|\.ts$/, "");
  return siblings
    .filter((f) => f.startsWith(`${stem}.`) && f.endsWith(".test.ts"))
    .map((f) => join(dirname(source), f));
}

type Kill = (pid: number, signal: NodeJS.Signals) => unknown;
type Run = (
  command: string,
  args: string[],
  options: { stdio: "ignore" },
) => unknown;

/**
 * Kills a process and everything under it. Off Windows the process leads its own group (spawned
 * detached), so the group gets SIGKILL; Windows has no process groups, so taskkill walks the tree.
 * The platform and both effects are parameters so one test run covers both ways on any system.
 */
export function killTree(
  pid: number,
  platform: NodeJS.Platform = process.platform,
  kill: Kill = process.kill.bind(process),
  run: Run = spawnSync,
): void {
  if (platform === "win32") {
    run("taskkill", ["/pid", String(pid), "/T", "/F"], { stdio: "ignore" });
  } else {
    kill(-pid, "SIGKILL");
  }
}

/** Runs a command in its own process group; at the timeout the whole group is killed. Resolves with the exit code, or "timeout". */
export function runBounded(
  command: string,
  args: string[],
  timeoutMs: number,
): Promise<number | "timeout"> {
  return new Promise((resolve) => {
    const child = spawn(command, args, { detached: true, stdio: "ignore" });
    const killGroup = () => {
      try {
        killTree(child.pid as number);
      } catch {
        // The group is already gone.
      }
    };
    const timer = setTimeout(() => {
      killGroup();
      resolve("timeout");
    }, timeoutMs);
    child.on("error", () => {
      clearTimeout(timer);
      resolve(1);
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      // A worker the run left behind must not outlive it.
      killGroup();
      resolve(code ?? 1);
    });
  });
}

export interface Report {
  total: number;
  survivors: string[];
}

export async function mutateStore(
  source: string,
  tests: string[],
  timeoutMs: number,
  run: (tests: string[], timeoutMs: number) => Promise<number | "timeout">,
  log: (line: string) => void = console.log,
): Promise<Report> {
  const original = readFileSync(source, "utf8");
  const lines = original.split("\n");
  const all = mutants(original);
  const survivors: string[] = [];
  const restore = () => writeFileSync(source, original);
  const onSignal = () => {
    restore();
    process.exit(130);
  };
  process.once("SIGINT", onSignal);
  process.once("SIGTERM", onSignal);
  try {
    for (const m of all) {
      const next = lines.slice();
      next[m.line] = m.text;
      writeFileSync(source, next.join("\n"));
      if ((await run(tests, timeoutMs)) === 0) {
        const survivor = `SURVIVED ${source}:${m.line + 1} ${m.what} | ${(lines[m.line] as string).trim().slice(0, 100)}`;
        survivors.push(survivor);
        log(survivor);
      }
    }
  } finally {
    restore();
    process.off("SIGINT", onSignal);
    process.off("SIGTERM", onSignal);
  }
  return { total: all.length, survivors };
}

const vitest = (tests: string[], timeoutMs: number) =>
  runBounded(
    "npx",
    ["vitest", "run", ...tests, "--coverage.enabled=false", "--reporter=dot"],
    timeoutMs,
  );

export async function run(
  argv: string[],
  runTests: typeof vitest = vitest,
): Promise<number> {
  let timeoutMs = 20_000;
  let count = false;
  const sources: string[] = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i] as string;
    if (arg === "--timeout") timeoutMs = Number(argv[++i]) * 1000;
    else if (arg === "--count") count = true;
    else sources.push(arg);
  }
  if (sources.length === 0 || !(timeoutMs > 0)) {
    console.error(
      "usage: node scripts/mutate-store.ts [--timeout seconds] [--count] <store source>...",
    );
    return 2;
  }
  let survived = 0;
  for (const source of sources) {
    const tests = testsFor(source, readdirSync(dirname(source)));
    if (tests.length === 0) {
      console.log(`NOTEST ${source}`);
      continue;
    }
    if (count) {
      console.log(
        `${source} ${mutants(readFileSync(source, "utf8")).length} mutants`,
      );
      continue;
    }
    const report = await mutateStore(source, tests, timeoutMs, runTests);
    console.log(
      `${source}: ${report.total} mutants, ${report.survivors.length} survived`,
    );
    survived += report.survivors.length;
  }
  return survived > 0 ? 1 : 0;
}

// One statement that always runs, so a test import covers it; only a command-line start does the work.
if (import.meta.main) process.exitCode = await run(process.argv.slice(2));
