// SPDX-License-Identifier: AGPL-3.0-or-later
import { readFileSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
  cleanGitEnv,
  judge,
  parseDiff,
  exclusionOrderError,
  parseExclusions,
  readExclusions,
  parseLcov,
  mergeCoverage,
  staleExclusions,
  staleMessage,
  runFromArgs,
  run,
  git,
  type Exclusion,
} from "./diff-coverage.ts";

const diff = `diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -2,0 +3,2 @@ fn x
+let a = 1;
+let b = 2;
@@ -9 +11 @@
-old
+new
diff --git a/gone.rs b/gone.rs
--- a/gone.rs
+++ /dev/null
@@ -1,2 +0,0 @@
-x
-y
`;

describe("parseDiff", () => {
  it("numbers added lines in the new file and skips deletions", () => {
    expect(parseDiff(diff)).toEqual([
      { path: "src/a.rs", line: 3, text: "let a = 1;" },
      { path: "src/a.rs", line: 4, text: "let b = 2;" },
      { path: "src/a.rs", line: 11, text: "new" },
    ]);
  });
});

describe("parseDiff details", () => {
  it("skips a malformed hunk header and files whose diff header has no path", () => {
    expect(
      parseDiff(
        "diff --git a/a.rs b/a.rs\n+++ b/a.rs\n@@ nonsense @@\n+x\ndiff --git a/b b/b\n+++ /dev/null\n+y\n",
      ),
    ).toEqual([{ path: "a.rs", line: 0, text: "x" }]);
  });
});

describe("parseDiff added lines that look like headers", () => {
  const head = "diff --git a/ui/a.ts b/ui/a.ts\n--- a/ui/a.ts\n+++ b/ui/a.ts\n";

  it("keeps an added `++n;` (shown as `+++n;`) and numbers the rest of the hunk right", () => {
    const d = `${head}@@ -1,0 +2,3 @@\n+let n = 0;\n+++n;\n+return n;\n`;
    expect(parseDiff(d).map((a) => `${a.path}:${a.line}:${a.text}`)).toEqual([
      "ui/a.ts:2:let n = 0;",
      "ui/a.ts:3:++n;",
      "ui/a.ts:4:return n;",
    ]);
  });

  it("keeps an added `++ x` (shown as `+++ x`) in its file instead of switching path", () => {
    const d = `${head}@@ -1,0 +2,2 @@\n+++ x\n+y\n`;
    expect(parseDiff(d).map((a) => `${a.path}:${a.line}:${a.text}`)).toEqual([
      "ui/a.ts:2:++ x",
      "ui/a.ts:3:y",
    ]);
  });

  it("reads the next file's header after a hunk", () => {
    const d = `${head}@@ -1,0 +1 @@\n+a\ndiff --git a/ui/b.ts b/ui/b.ts\n--- a/ui/b.ts\n+++ b/ui/b.ts\n@@ -1,0 +5 @@\n+b\n`;
    expect(parseDiff(d).map((a) => `${a.path}:${a.line}`)).toEqual([
      "ui/a.ts:1",
      "ui/b.ts:5",
    ]);
  });
});

describe("parseLcov", () => {
  it("makes paths repository-relative and keeps the highest count of a repeated line", () => {
    const cov = parseLcov(
      "SF:/repo/crates/x/src/a.rs\nDA:3,0\nDA:3,2\nDA:4,0\nend_of_record\nSF:src/b.ts\nDA:1,1\nend_of_record\n",
      "/repo",
      "ui/",
    );
    expect(cov.get("crates/x/src/a.rs")?.get(3)).toBe(2);
    expect(cov.get("crates/x/src/a.rs")?.get(4)).toBe(0);
    expect(cov.get("ui/src/b.ts")?.get(1)).toBe(1);
  });
});

describe("parseLcov details", () => {
  it("merges two records of one file, reads CRLF reports and skips malformed or orphan DA lines", () => {
    const cov = parseLcov(
      "DA:1,1\r\nSF:/repo/a.ts\r\nDA:1,0\r\nDA:x,1\r\nDA:2,y\r\nend_of_record\r\nDA:9,9\r\nSF:/repo/a.ts\r\nDA:3,4\r\nend_of_record\r\n",
      "/repo",
      "",
    );
    expect([...cov.keys()]).toEqual(["a.ts"]);
    expect([...(cov.get("a.ts") ?? [])]).toEqual([
      [1, 0],
      [3, 4],
    ]);
  });
});

/**
 * A whole-file `*` entry excuses every line of a file, so it is only for a module that runs where the
 * gate's run cannot: a live or VM-only one. A new such file needs no edit here when it is named for what
 * it is (`live.rs`, `vm.rs`, a `vm_support/` folder); the files listed below are the whole-file entries
 * that predate the rule and each is its own reviewed exception. An ordinary file is refused: cover it,
 * or excuse its uncovered lines one by one.
 */
const WHOLE_FILE_MODULES = [
  /(^|\/)live\.rs$/,
  /(^|\/)vm\.rs$/,
  /(^|\/)vm_support\//,
];
const WHOLE_FILE_EXCEPTIONS = new Set([
  "crates/puddle-agent/src/capture/guard.rs",
  "crates/puddle-agent/src/capture/listen.rs",
  "crates/puddle-agent/src/capture/udp.rs",
  "crates/puddle-agent/src/editor.rs",
  "crates/puddle-app/src/quit_shortcut.rs",
  "crates/puddle-app/src/tray.rs",
  "crates/puddle-e2e/src/bin/puddle-lab-forgejo.rs",
  "crates/puddle-e2e/src/bin/puddle-soak.rs",
  "crates/puddle-secrets/src/keyring_store.rs",
  "crates/puddle-vm-tests/src/env/cleanup.rs",
  "crates/xtask/src/code_server.rs",
  "crates/xtask/src/lib.rs",
]);

/** One message per `*` entry that is not a single live-only or VM-only file with a reason, naming the entry. */
function wholeFileEntryErrors(entries: Exclusion[]): string[] {
  const errors: string[] = [];
  for (const e of entries.filter((x) => x.lines === "*")) {
    const at = `${e.file ?? "exclusions"}:${e.no ?? "?"} (${e.glob})`;
    if (/[*?[{]/.test(e.glob)) {
      errors.push(`${at}: a whole-file entry names one file, not a pattern`);
    } else if (
      !WHOLE_FILE_MODULES.some((re) => re.test(e.glob)) &&
      !WHOLE_FILE_EXCEPTIONS.has(e.glob)
    ) {
      errors.push(
        `${at}: a whole-file \`*\` is only for a live-only or VM-only module (live.rs, vm.rs, vm_support/); cover this file, or excuse its uncovered lines one by one`,
      );
    }
  }
  return errors;
}

describe("exclusions file", () => {
  it("refuses a line without any | and one without a closing |", () => {
    expect(() => parseExclusions("a.rs")).toThrow(
      'exclusions line 1: want "path glob | whole line, or * | [xN |] reason" (a reason is required)',
    );
    expect(() => parseExclusions("\n# c\na.rs | x")).toThrow(/line 3/);
  });

  it("needs a reason on every entry", () => {
    expect(() => parseExclusions("a.rs | * |")).toThrow(/reason is required/);
    expect(() => parseExclusions("a.rs | *")).toThrow(/reason is required/);
  });
  it("ignores comments and blank lines and keeps a | inside the reason", () => {
    const [e] = parseExclusions(
      "# c\n\ncrates/**/win.rs | * | OS glue | tier W\n",
    );
    expect(e).toMatchObject({
      glob: "crates/**/win.rs",
      lines: "*",
      max: 1,
      reason: "OS glue | tier W",
    });
  });
  it("reads a count, and several lines joined with a backslash n", () => {
    const [e] = parseExclusions(
      "a.rs | let value = load(path)?; | x3 | three copies, none reachable",
    );
    expect(e).toMatchObject({ max: 3, reason: "three copies, none reachable" });
    const [f] = parseExclusions(
      "a.rs | let value = load(path) \\n )?; | the error arm",
    );
    expect(f?.lines).toEqual(["let value = load(path)", ")?;"]);
  });
  it("reads a backslash n in the code as part of the line, and \\\\n as a line break after a backslash", () => {
    const [e] = parseExclusions(
      'a.rs | return Err(format!("exited early\\\\n{}", why())); | a string with a newline escape',
    );
    expect(e?.lines).toEqual([
      'return Err(format!("exited early\\n{}", why()));',
    ]);
  });
  it("keeps a lone backslash that escapes nothing", () => {
    const [e] = parseExclusions(
      'a.rs | let pattern = r"\\d+"; | a regex with a backslash',
    );
    expect(e?.lines).toEqual(['let pattern = r"\\d+";']);
  });
  it("names the first entry that stands before the one above it", () => {
    const text =
      "# h\na.rs | one one one one one one | r\n\n# c\nb.rs | x | r\na.rs | two two two two two two | r";
    expect(exclusionOrderError(text)).toMatch(/line 6 belongs before line 5/);
  });
  it("orders by path glob, then by the whole line, and lets comments sit anywhere", () => {
    expect(exclusionOrderError("")).toBeUndefined();
    expect(
      exclusionOrderError(
        "# h\na.rs | b | r\n# c\na.rs | c | r\na.rs/x | a | r\n",
      ),
    ).toBeUndefined();
    expect(exclusionOrderError("a.rs | c | r\na.rs | b | r")).toMatch(/line 2/);
  });
  it("readExclusions reads a folder of per-crate files and refuses another crate's entry", () => {
    const dir = mkdtempSync(join(tmpdir(), "excl-"));
    try {
      writeFileSync(join(dir, "a.txt"), "# h\ncrates/a/src/x.rs | * | r\n");
      writeFileSync(join(dir, "ui.txt"), "ui/src/y.ts | * | r\n");
      writeFileSync(join(dir, "notes.md"), "not an exclusion file");
      expect(readExclusions(dir).map((e) => e.glob)).toEqual([
        "crates/a/src/x.rs",
        "ui/src/y.ts",
      ]);
      writeFileSync(join(dir, "a.txt"), "crates/b/src/x.rs | * | r\n");
      expect(() => readExclusions(dir)).toThrow(
        /a\.txt: "crates\/b\/src\/x\.rs" is not under crates\/a\//,
      );
      writeFileSync(
        join(dir, "a.txt"),
        "crates/a/z.rs | * | r\ncrates/a/y.rs | * | r\n",
      );
      expect(() => readExclusions(dir)).toThrow(/a\.txt: .*belongs before/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
  it("readExclusions refuses an unsorted file and reads a sorted one", () => {
    const dir = mkdtempSync(join(tmpdir(), "excl-"));
    try {
      const file = join(dir, "ex.txt");
      writeFileSync(file, "b.rs | * | r\na.rs | * | r\n");
      expect(() => readExclusions(file)).toThrow(/belongs before line 1/);
      writeFileSync(file, "a.rs | * | r\nb.rs | * | r\n");
      expect(readExclusions(file).map((e) => e.glob)).toEqual(["a.rs", "b.rs"]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
  it("keeps the committed files sorted", () => {
    const file = join(
      import.meta.dirname,
      "../../scripts/full-coverage-exclusions.txt",
    );
    expect(exclusionOrderError(readFileSync(file, "utf8"))).toBeUndefined();
  });
  it("accepts every entry of the committed folder, each in its own crate's file", () => {
    const entries = readExclusions(
      join(import.meta.dirname, "../../scripts/diff-coverage-exclusions"),
    );
    expect(entries.length).toBeGreaterThan(100);
    expect(wholeFileEntryErrors(entries)).toEqual([]);
  });
  it("refuses a whole-file entry for an ordinary file, and one with a wildcard path", () => {
    const entry = (glob: string, reason = "needs a booted microVM") =>
      parseExclusions(`${glob} | * | ${reason}`);
    expect(
      wholeFileEntryErrors(entry("crates/a/src/runtime/live.rs")),
    ).toEqual([]);
    expect(
      wholeFileEntryErrors(entry("crates/a/src/vm_support/kit/guest.rs")),
    ).toEqual([]);
    expect(wholeFileEntryErrors(entry("crates/a/src/store.rs"))).toEqual([
      expect.stringContaining("crates/a/src/store.rs"),
    ]);
    expect(wholeFileEntryErrors(entry("crates/a/src/*/live.rs"))).toEqual([
      expect.stringContaining("one file"),
    ]);
  });
  it.each([
    ")?;",
    "}",
    "return;",
    ".await",
    "format!(",
    "host_port,",
    "Ok(())",
  ])("refuses the one-token text %s", (text) => {
    expect(() => parseExclusions(`a.rs | ${text} | reason`)).toThrow(
      /too short to name one line/,
    );
  });
  it("refuses a short text that only looks long once its lines are joined by a gap", () => {
    expect(() => parseExclusions("a.rs | } \\n | reason")).toThrow(
      /too short|empty line/,
    );
    expect(() => parseExclusions("a.rs | x \\n )?; | reason")).toThrow(
      /too short/,
    );
  });
});

describe("judge", () => {
  const cov = new Map([
    [
      "src/a.rs",
      new Map([
        [3, 1],
        [4, 0],
        [11, 0],
      ]),
    ],
  ]);
  const added = parseDiff(diff);
  // The file as it is on disk: lines 3, 4 and 11 are the added ones.
  const file = [
    "fn a() {",
    "    start();",
    "    let a = 1;",
    "    let b = compute_the_value()?;",
    ...Array.from({ length: 6 }, () => "    pad();"),
    "    new_line_of_the_change();",
    "}",
  ];
  const source = (path: string) => (path === "src/a.rs" ? file : undefined);

  it("fails an executable line that never ran, ignores lines with no data, and says so for unmeasured files", () => {
    const r = judge(
      [...added, { path: "src/new.rs", line: 1, text: "x" }],
      cov,
      [],
    );
    expect(r.covered).toBe(1);
    expect(r.uncovered.map((u) => u.line)).toEqual([4, 11]);
    expect(r.notMeasured).toEqual(["src/new.rs"]);
  });

  it("skips an added line that has no coverage data", () => {
    const r = judge([{ path: "src/a.rs", line: 99, text: "// note" }], cov, []);
    expect(r).toEqual({
      uncovered: [],
      covered: 0,
      excluded: 0,
      notMeasured: [],
    });
  });

  it("accepts a listed exclusion by file and whole line text, and marks it used", () => {
    const ex = parseExclusions(
      "src/*.rs | new_line_of_the_change(); | reason one\nsrc/a.rs | let b = compute_the_value()?; | reason two",
    );
    const r = judge(added, cov, ex, source);
    expect(r.uncovered).toEqual([]);
    expect(r.excluded).toBe(2);
    expect(ex.every((e) => e.used)).toBe(true);
  });

  it("does not let a part of a line, another file or other text through", () => {
    const ex = parseExclusions(
      [
        "src/b.rs | * | other file",
        "src/a.rs | nothing here at all, no line | other text",
        // A part of line 4 and of line 11: the old matcher took these.
        "src/a.rs | let b = compute_the_value() | a prefix",
        "src/a.rs | new_line_of_the_chan | a part",
      ].join("\n"),
    );
    expect(judge(added, cov, ex, source).uncovered).toHaveLength(2);
    expect(ex.some((e) => e.used)).toBe(false);
  });

  it("fails a new uncovered line of the same shape as an excused one", () => {
    // `let b = compute_the_value()?;` is excused; a later change adds `let c = other_value()?;`.
    const ex = parseExclusions(
      "src/a.rs | let b = compute_the_value()?; | reason",
    );
    const later = [...file];
    later[4] = "    let c = other_value()?;";
    const r = judge(
      [
        {
          path: "src/a.rs",
          line: 4,
          text: "    let b = compute_the_value()?;",
        },
        { path: "src/a.rs", line: 5, text: "    let c = other_value()?;" },
      ],
      new Map([
        [
          "src/a.rs",
          new Map([
            [4, 0],
            [5, 0],
          ]),
        ],
      ]),
      ex,
      () => later,
    );
    expect(r.excluded).toBe(1);
    expect(r.uncovered.map((u) => u.line)).toEqual([5]);
  });

  it("stops excusing a text once the file holds more copies than the count allows", () => {
    const twice = [...file, "    let b = compute_the_value()?;"];
    const ex = parseExclusions(
      "src/a.rs | let b = compute_the_value()?; | reason",
    );
    const notes: string[] = [];
    const r = judge(added, cov, ex, () => twice, notes);
    expect(r.uncovered.map((u) => u.line)).toEqual([4, 11]);
    expect(notes[0]).toMatch(/allows 1 place\(s\) in a file, src\/a.rs has 2/);
    const counted = parseExclusions(
      "src/a.rs | let b = compute_the_value()?; | x2 | two copies, neither reachable",
    );
    expect(
      judge(added, cov, counted, () => twice).uncovered.map((u) => u.line),
    ).toEqual([11]);
  });

  it("pins a short closing line to the line above it", () => {
    const f = [
      "call_the_thing(",
      "    with_an_argument",
      ")?;",
      "other(",
      ")?;",
    ];
    const ex = parseExclusions(
      "a.rs | call_the_thing( \\n with_an_argument \\n )?; | reason",
    );
    const c = new Map([
      [
        "a.rs",
        new Map([
          [3, 0],
          [5, 0],
        ]),
      ],
    ]);
    const r = judge(
      [
        { path: "a.rs", line: 3, text: ")?;" },
        { path: "a.rs", line: 5, text: ")?;" },
      ],
      c,
      ex,
      () => f,
    );
    expect(r.excluded).toBe(1);
    expect(r.uncovered.map((u) => u.line)).toEqual([5]);
  });

  it("compares trimmed, so an indent change keeps an entry matching", () => {
    const ex = parseExclusions("a.rs | let b = compute_the_value()?; | reason");
    const r = judge(
      [{ path: "a.rs", line: 1, text: "\t\tlet b = compute_the_value()?;" }],
      new Map([["a.rs", new Map([[1, 0]])]]),
      ex,
      () => ["        let b = compute_the_value()?;"],
    );
    expect(r.excluded).toBe(1);
  });

  it("lets * excuse every uncovered line of a file", () => {
    const ex = parseExclusions("src/a.rs | * | whole-file OS glue");
    expect(judge(added, cov, ex, source).uncovered).toEqual([]);
  });
});

describe("runFromArgs", () => {
  it("refuses a call without --base, --lcov and --exts, naming the usage", () => {
    expect(() => runFromArgs(["--base", "HEAD", "--lcov", "x"])).toThrow(
      /^usage: diff-coverage\.ts --base <rev> --lcov <file>\[,<file>\.\.\.\] --exts/,
    );
  });

  it("labels its messages diff-coverage by default", () => {
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    const code = runFromArgs([
      ...["--base", "HEAD", "--lcov", "/nonexistent/l.info", "--exts", ".rs"],
    ]);
    vi.restoreAllMocks();
    expect(code).toBe(1);
    expect(err.mock.calls).toEqual([
      [
        "diff-coverage: /nonexistent/l.info not found; run the coverage gate first",
      ],
    ]);
  });

  it("reads the options from the command line and takes the label from --label", () => {
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    const code = runFromArgs([
      ...["--base", "HEAD", "--lcov", "/nonexistent/l.info", "--exts", ".rs"],
      ...["--label", "mine", "--prefix", "ui/", "--exclusions", "/x"],
    ]);
    vi.restoreAllMocks();
    expect(code).toBe(1);
    expect(err.mock.calls).toEqual([
      ["mine: /nonexistent/l.info not found; run the coverage gate first"],
    ]);
  });
});

describe("run output", () => {
  it("ends a failing run with the verdict line, after the notes and the uncovered list", () => {
    const dir = mkdtempSync(join(tmpdir(), "diffcov-"));
    const sh = (...a: string[]) => git(a, dir);
    sh("init", "-q");
    sh("config", "user.email", "t@example.com");
    sh("config", "user.name", "t");
    writeFileSync(join(dir, "a.rs"), "fn a() {}\n");
    sh("add", ".");
    sh("commit", "-q", "-m", "base");
    writeFileSync(join(dir, "a.rs"), "fn a() {}\nfn b() {}\n");
    writeFileSync(join(dir, "l.info"), "SF:a.rs\nDA:2,0\nend_of_record\n");
    const out = vi.spyOn(console, "log").mockImplementation(() => {});
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    const code = run(
      {
        base: "HEAD",
        lcov: join(dir, "l.info"),
        exts: [".rs"],
        prefix: "",
        label: "dc",
      },
      dir,
    );
    vi.restoreAllMocks();
    rmSync(dir, { recursive: true, force: true });
    expect(code).toBe(1);
    expect(out.mock.calls).toEqual([]);
    expect(err.mock.calls.at(-1)).toEqual([
      "dc FAILED: 1 uncovered line(s), 0 stale exclusion(s); details above",
    ]);
    expect(String(err.mock.calls[0]?.[0])).toMatch(/1 added or changed line/);
  });
});

describe("cleanGitEnv", () => {
  it("cleans the process environment when none is given", () => {
    vi.stubEnv("GIT_DIR", "x");
    vi.stubEnv("PUDDLE_KEEP", "1");
    const env = cleanGitEnv();
    vi.unstubAllEnvs();
    expect(env["GIT_DIR"]).toBeUndefined();
    expect(env["PUDDLE_KEEP"]).toBe("1");
  });

  it("drops the variables a git hook exports and keeps the rest", () => {
    const env = cleanGitEnv({
      GIT_DIR: "x",
      GIT_INDEX_FILE: "y",
      GIT_WORK_TREE: "z",
      PATH: "p",
    });
    expect(env).toEqual({ PATH: "p" });
  });
});

describe("mergeCoverage", () => {
  it("keeps the highest count per line over all the reports", () => {
    const a = new Map([
      [
        "f.rs",
        new Map([
          [1, 0],
          [2, 5],
        ]),
      ],
    ]);
    const b = new Map([
      [
        "f.rs",
        new Map([
          [1, 3],
          [2, 1],
        ]),
      ],
      ["g.rs", new Map([[9, 0]])],
    ]);
    expect(mergeCoverage([a, b])).toEqual(
      new Map([
        [
          "f.rs",
          new Map([
            [1, 3],
            [2, 5],
          ]),
        ],
        ["g.rs", new Map([[9, 0]])],
      ]),
    );
  });
});

describe("staleExclusions", () => {
  const file = [
    "fn a() {",
    "    let excused_line = compute_one()?;",
    "    let other_line = compute_two()?;",
    "}",
  ];
  const source = (path: string) => (path === "src/a.rs" ? file : undefined);
  const files = ["src/a.rs", "src/b.rs"];
  const entries = (text: string) => parseExclusions(text);
  const never = new Map([["src/a.rs", new Map([[2, 0]])]]);

  it("keeps an entry whose line is still in the file and still never runs", () => {
    const e = entries("src/a.rs | let excused_line = compute_one()?; | why");
    expect(staleExclusions(e, files, never, source)).toEqual([]);
  });

  it("keeps an entry whose line the report lists as not executable (code compiled out of this run)", () => {
    const e = entries("src/a.rs | let excused_line = compute_one()?; | why");
    const cov = new Map([["src/a.rs", new Map([[3, 1]])]]);
    expect(staleExclusions(e, files, cov, source)).toEqual([]);
  });

  it("flags an entry whose text is gone from every file under its glob, naming the file and line", () => {
    const text = "src/a.rs | let removed_line = compute_one()?; | why\n";
    const e = entries(text);
    e[0]!.file = "scripts/ex/crate.txt";
    const stale = staleExclusions(e, files, never, source);
    expect(stale.map((s) => s.why)).toEqual([
      "no file under its path glob holds its text any more",
    ]);
    expect(staleMessage(stale[0]!)).toBe(
      'scripts/ex/crate.txt:1: stale exclusion "src/a.rs | let removed_line = compute_one()?;": no file under its path glob holds its text any more; delete the entry',
    );
  });

  it("names an entry without a file or a number as line ? of the text", () => {
    const entry = entries(
      "src/a.rs | let excused_line = compute_one()?; | why",
    )[0]!;
    delete entry.no;
    expect(staleMessage({ entry, why: "w", fails: true })).toBe(
      'line ?: stale exclusion "src/a.rs | let excused_line = compute_one()?;": w; delete the entry',
    );
    expect(
      staleMessage({ entry: { ...entry, no: 4 }, why: "w", fails: true }),
    ).toMatch(/^line 4:/);
    expect(
      staleMessage({
        entry: { ...entry, file: "ex/c.txt" },
        why: "w",
        fails: true,
      }),
    ).toMatch(/^ex\/c\.txt:\?:/);
  });

  it("flags an entry whose line was rewritten into a different line", () => {
    const e = entries("src/a.rs | let excused_line = compute_one(); | why");
    expect(staleExclusions(e, files, never, source)).toHaveLength(1);
  });

  it("keeps a multi-line entry while one of its lines never runs, even if the last one does", () => {
    const two = {
      "src/m.rs": ["if first {", "    second()?;", "}"],
    };
    const src = (path: string) => two[path as keyof typeof two];
    const e = entries("src/m.rs | if first {\\nsecond()?;\\n} | why");
    const race = new Map([
      [
        "src/m.rs",
        new Map([
          [1, 4],
          [2, 0],
          [3, 4],
        ]),
      ],
    ]);
    expect(staleExclusions(e, ["src/m.rs"], race, src)).toEqual([]);
    const all = new Map([
      [
        "src/m.rs",
        new Map([
          [1, 4],
          [2, 1],
          [3, 4],
        ]),
      ],
    ]);
    expect(staleExclusions(e, ["src/m.rs"], all, src)).toHaveLength(1);
  });

  it("flags an entry whose line a test now runs", () => {
    const e = entries("src/a.rs | let excused_line = compute_one()?; | why");
    const cov = new Map([["src/a.rs", new Map([[2, 3]])]]);
    const stale = staleExclusions(e, files, cov, source);
    expect(stale.map((s) => s.why)).toEqual([
      "a test now runs every line it excuses",
    ]);
  });

  it("judges a racy line the same whatever the order or number of the reports that ran it", () => {
    const e = entries("src/a.rs | let excused_line = compute_one()?; | why");
    const ran = new Map([["src/a.rs", new Map([[2, 7]])]]);
    const missed = new Map([["src/a.rs", new Map([[2, 0]])]]);
    for (const reports of [
      [ran, missed],
      [missed, ran],
      [ran, ran, missed],
      [missed, ran, ran],
    ]) {
      expect(staleExclusions(e, files, reports, source)).toEqual([]);
    }
  });

  it("fails an entry only when every one of several reports ran it, and only notes it for one report", () => {
    const e = entries("src/a.rs | let excused_line = compute_one()?; | why");
    const ran = new Map([["src/a.rs", new Map([[2, 7]])]]);
    const [one] = staleExclusions(e, files, [ran], source);
    expect(one).toMatchObject({
      why: "a test now runs every line it excuses",
      fails: false,
    });
    const [two] = staleExclusions(e, files, [ran, ran], source);
    expect(two).toMatchObject({
      why: "a test ran every line it excuses in all 2 reports",
      fails: true,
    });
  });

  it("keeps an entry when one of several reports does not measure the file", () => {
    const e = entries("src/a.rs | let excused_line = compute_one()?; | why");
    const ran = new Map([["src/a.rs", new Map([[2, 7]])]]);
    expect(staleExclusions(e, files, [ran, new Map()], source)).toEqual([]);
  });

  it("keeps an entry while one of its places still never runs", () => {
    const twice = [...file, "    let excused_line = compute_one()?;"];
    const e = entries(
      "src/a.rs | let excused_line = compute_one()?; | x2 | why",
    );
    const cov = new Map([
      [
        "src/a.rs",
        new Map([
          [2, 1],
          [5, 0],
        ]),
      ],
    ]);
    expect(staleExclusions(e, files, cov, () => twice)).toEqual([]);
  });

  it("flags a whole-file entry only when no file matches its glob", () => {
    expect(
      staleExclusions(entries("src/a.rs | * | why"), files, never, source),
    ).toEqual([]);
    expect(
      staleExclusions(entries("src/gone.rs | * | why"), files, never, source),
    ).toHaveLength(1);
  });

  it("flags an entry whose glob names more than one file", () => {
    const e = entries("src/*.rs | let excused_line = compute_one()?; | why");
    const [stale] = staleExclusions(e, files, never, source, [".rs"]);
    expect(stale?.fails).toBe(true);
    expect(stale?.why).toBe(
      "its path glob matches 2 files (src/a.rs, src/b.rs); name the one file",
    );
  });

  it("counts only the files of the run's own languages when it names the files", () => {
    const e = entries("src/* | let excused_line = compute_one()?; | why");
    const mixed = ["src/a.rs", "src/a.ts"];
    expect(staleExclusions(e, mixed, never, source, [".rs"])).toEqual([]);
    expect(
      staleExclusions(e, mixed, never, source, [".rs", ".ts"]),
    ).toHaveLength(1);
  });

  it("flags an entry for a file no report lists, since its lines are never measured", () => {
    const e = entries("src/b.rs | * | why");
    const [stale] = staleExclusions(e, files, never, source, [".rs"]);
    expect(stale?.fails).toBe(true);
    expect(stale?.why).toBe(
      "no coverage report lists src/b.rs, so its lines are never measured and cannot fail",
    );
  });

  it("only notes it when the report is of some crates (the fast gate)", () => {
    const e = entries("src/b.rs | * | why");
    const [stale] = staleExclusions(e, files, never, source, [".rs"], false);
    expect(stale?.fails).toBe(false);
  });

  it("leaves an entry of another language to that language's run", () => {
    const e = entries("src/c.ts | * | why");
    expect(
      staleExclusions(e, [...files, "src/c.ts"], never, source, [".rs"]),
    ).toEqual([]);
  });

  it("reads the glob across directories and ignores a file that is not on disk", () => {
    const e = entries("src/**/*.rs | let excused_line = compute_one()?; | why");
    expect(
      staleExclusions(e, ["src/x/a.rs"], never, () => undefined),
    ).toHaveLength(1);
  });
});
