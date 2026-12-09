// SPDX-License-Identifier: AGPL-3.0-or-later
// The diff-coverage gate (docs/STANDARDS.md, "Coverage"): every line a change adds or changes in
// code that a coverage run measured must be executed by a test, or sit in the reviewed exclusion
// file (scripts/diff-coverage-exclusions/<crate>.txt: `path glob | whole line, or * | [xN |] reason`).
//
// How an exclusion matches (a pass must not hide a later untested line of the same shape):
// - The text is a whole line, compared trimmed, never a part of one. Several lines are joined with
//   the two characters `\n`; the entry then needs those lines directly above the last one as well,
//   which is how a bare `)?;` or `}` is pinned to the statement it ends. A backslash escapes
//   the next character, since `|` separates the fields: `\|` is a bar and `\\` a backslash in the code.
// - A run of added lines that the same diff removes elsewhere (same trimmed text, same order, 20 letters
//   and digits or more: `diff-moved.ts`) only moved, so it is not judged: a file split needs no entries.
//   The gate has no coverage report of the base, so a moved line that a test covered before the move
//   and no longer does is caught only by the workspace ratchet (STANDARDS.md, "Coverage").
// - The file may hold at most N places where the text matches (`xN`, default 1). A copy added later
//   makes the count N+1 and the entry stops excusing anything in that file, visibly.
// - An entry whose text is gone from every file under its glob fails the gate, named by exclusion file and
//   line (`staleExclusions`). One whose every place now runs in a test fails only when `--lcov` lists two or
//   more reports (comma-separated, the coverage reports of separate runs) and EVERY one measured every line
//   covered; with one report it is only noted. A racy or run-dependent line reads covered in one run and not
//   in the next, so a single report cannot judge it: one report that misses a line keeps the entry, whatever
//   the order or number of the others. An added line counts as covered when any of the reports ran it.
// - A text under 20 characters is refused when the file is parsed. `*` (a whole file, for code that
//   only another OS or a VM runs) is the one wildcard and stays a reviewed whole-file choice.
//
// Usage: node scripts/diff-coverage.ts --base <rev> --lcov <file>[,<file>...] --exts .rs[,.ts] [--prefix ui/]
//          [--exclusions <file>] [--label <name>] [--partial]
// `--base` is the commit the change is measured from (merge base locally, PR or push base in CI);
// the diff is that commit against the working tree. `--lcov` is an lcov report whose `SF:` paths
// are absolute or relative to `--prefix` (a directory under the repository root, default "").
//
// What it can't see (a pass is not proof of tested behaviour):
// - Lines without coverage data: comments, blank lines, declarations, and code compiled out of the
//   measured build (`cfg(windows)` lines inside a Linux run). Only executable lines can fail.
// - Whole files absent from the report (types-only files, files not compiled here): listed as
//   "not measured", never failed.
// - Line coverage, not branch or region: a line where one branch ran counts as covered.
// - Untracked files: `git diff` only sees tracked ones, so `git add -N <file>` before running by hand.
// - A covered line is not an asserted line: it says a test ran it, not that a test checked it.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { runCli } from "./cli.ts";
import { movedLines } from "./diff-moved.ts";

/** Execution counts per line, per repository-relative path. */
export type Coverage = Map<string, Map<number, number>>;

/** One line a change adds: where, and its text (for exclusion matching and the report). */
export interface AddedLine {
  path: string;
  line: number;
  text: string;
}

export interface Exclusion {
  glob: string;
  /** `*`, or the whole trimmed lines (in file order) the excused line ends. */
  lines: string[] | "*";
  /** The text as written, for messages. */
  needle: string;
  /** Most places in one file where the text may match. */
  max: number;
  reason: string;
  used: boolean;
  /** The exclusion file and 1-based line the entry was read from, for messages (set by `readExclusions`). */
  file?: string;
  no?: number;
}

/** The shortest text an entry may have; shorter ones are one token that fits any file's lines. */
export const MIN_TEXT = 20;
/** Written between lines in an entry that needs the lines above its last one. */
export const LINE_JOIN = "\\n";

/** The lines of a repository file as it is on disk now, or undefined when there is none. */
export type Source = (path: string) => string[] | undefined;

const posix = (p: string) => p.split("\\").join("/");

/** Parses an lcov report; a line seen twice (generic instantiations) keeps its highest count. */
export function parseLcov(
  text: string,
  repoRoot: string,
  prefix: string,
): Coverage {
  const out: Coverage = new Map();
  let current: Map<number, number> | undefined;
  for (const raw of text.split(/\r?\n/)) {
    if (raw.startsWith("SF:")) {
      const file = raw.slice(3);
      const abs = resolve(repoRoot, prefix, file);
      const path = posix(relative(repoRoot, abs));
      current = out.get(path) ?? new Map();
      out.set(path, current);
    } else if (raw.startsWith("DA:") && current) {
      const [no, count] = raw.slice(3).split(",");
      const line = Number(no);
      const hits = Number(count);
      if (Number.isInteger(line) && Number.isFinite(hits)) {
        current.set(line, Math.max(current.get(line) ?? 0, hits));
      }
    } else if (raw === "end_of_record") {
      current = undefined;
    }
  }
  return out;
}

/** Parses `git diff -U0` output into the added lines (new-file numbering). */
export function parseDiff(diff: string): AddedLine[] {
  const out: AddedLine[] = [];
  let path: string | undefined;
  let next = 0;
  let inHunk = false;
  for (const raw of diff.split("\n")) {
    if (raw.startsWith("diff --git ")) {
      inHunk = false;
    } else if (!inHunk && raw.startsWith("+++ ")) {
      path =
        raw === "+++ /dev/null"
          ? undefined
          : posix(raw.slice(4).replace(/^b\//, ""));
    } else if (raw.startsWith("@@")) {
      const m = /^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(raw);
      if (m) next = Number(m[1]);
      inHunk = true;
    } else if (inHunk && path && raw.startsWith("+")) {
      out.push({ path, line: next, text: raw.slice(1) });
      next += 1;
    }
  }
  return out;
}

/**
 * Index of the next field separator `|` at or after `from`, or -1. A backslash escapes the
 * character after it, so `\|` and `\\` never separate.
 */
function bar(line: string, from: number): number {
  for (let i = from; i < line.length; i += 1) {
    if (line[i] === "\\") i += 1;
    else if (line[i] === "|") return i;
  }
  return -1;
}

/** The lines an entry's text stands for: `\n` ends a line, `\|` is a bar, `\\` is a backslash. */
function decodeLines(text: string): string[] {
  const lines: string[] = [""];
  const put = (t: string) => lines.splice(-1, 1, (lines.at(-1) ?? "") + t);
  for (let i = 0; i < text.length; i += 1) {
    const c = text[i] as string;
    if (c !== "\\") put(c);
    else if (text[i + 1] === "n") {
      lines.push("");
      i += 1;
    } else if (text[i + 1] === "|" || text[i + 1] === "\\") {
      put(text[i + 1] as string);
      i += 1;
    } else put(c);
  }
  return lines.map((l) => l.trim());
}

/** Exclusion file: `path glob | whole line (or *) | [xN |] reason`, `#` comments, blanks ignored. */
export function parseExclusions(text: string): Exclusion[] {
  const out: Exclusion[] = [];
  for (const [i, raw] of text.split(/\r?\n/).entries()) {
    const line = raw.trim();
    if (line === "" || line.startsWith("#")) continue;
    const first = bar(line, 0);
    const second = first < 0 ? -1 : bar(line, first + 1);
    const glob = first < 0 ? "" : line.slice(0, first).trim();
    const needle = second < 0 ? "" : line.slice(first + 1, second).trim();
    let reason = second < 0 ? "" : line.slice(second + 1).trim();
    let max = 1;
    const count = /^x([1-9]\d*)\s*\|\s*/.exec(reason);
    if (count) {
      max = Number(count[1]);
      reason = reason.slice(count[0].length).trim();
    }
    if (!glob || !needle || !reason) {
      throw new Error(
        `exclusions line ${i + 1}: want "path glob | whole line, or * | [xN |] reason" (a reason is required)`,
      );
    }
    if (needle === "*") {
      out.push({
        glob,
        lines: "*",
        needle,
        max,
        reason,
        used: false,
        no: i + 1,
      });
      continue;
    }
    const lines = decodeLines(needle);
    if (lines.some((l) => l === "") || lines.join(" ").length < MIN_TEXT) {
      throw new Error(
        `exclusions line ${i + 1}: "${needle}" is too short to name one line (under ${MIN_TEXT} characters, or an empty line). Write the whole line, or put the line above it first, joined with ${LINE_JOIN}; use * for a whole file`,
      );
    }
    out.push({ glob, lines, needle, max, reason, used: false, no: i + 1 });
  }
  return out;
}

/**
 * The first entry that stands before the one above it, as a message, or undefined when the file is in order.
 * Entries are sorted by path glob, then by the whole line, comparing code units; comments and blanks may sit
 * anywhere. Two pull requests that add entries for different files then rarely edit neighbouring lines, so
 * they merge without a conflict (an append at the end of the file always conflicted).
 */
export function exclusionOrderError(text: string): string | undefined {
  let prev: { key: [string, string]; no: number } | undefined;
  for (const [i, raw] of text.split(/\r?\n/).entries()) {
    const line = raw.trim();
    if (line === "" || line.startsWith("#")) continue;
    const first = bar(line, 0);
    const key: [string, string] = [
      first < 0 ? line : line.slice(0, first).trim(),
      line,
    ];
    if (
      prev &&
      (key[0] < prev.key[0] || (key[0] === prev.key[0] && key[1] < prev.key[1]))
    ) {
      return `exclusions line ${i + 1} belongs before line ${prev.no}: keep the entries sorted by path glob, then by the whole line, so two pull requests rarely edit the same lines (land.sh sorts a merge)`;
    }
    prev = { key, no: i + 1 };
  }
  return undefined;
}

export function globToRegExp(glob: string): RegExp {
  let re = "";
  for (let i = 0; i < glob.length; i += 1) {
    const c = glob[i] as string;
    if (c === "*" && glob[i + 1] === "*") {
      re += ".*";
      i += 1;
    } else if (c === "*") re += "[^/]*";
    else re += c.replace(/[.+?^${}()|[\]\\]/g, "\\$&");
  }
  return new RegExp(`^${re}$`);
}

export interface Report {
  /** Added lines that are executable and never ran, and match no exclusion. */
  uncovered: AddedLine[];
  /** Added lines that are executable and ran. */
  covered: number;
  /** Added lines an exclusion accepted (only those that would have failed). */
  excluded: number;
  /** Changed files with no entry in the coverage report. */
  notMeasured: string[];
}

/** Whether `lines` end at 1-based line `at` of `file`, compared trimmed. */
export function endsAt(file: string[], at: number, lines: string[]): boolean {
  const start = at - lines.length;
  if (start < 0) return false;
  return lines.every((l, k) => (file[start + k] ?? "").trim() === l);
}

/** How many places in `file` the entry's lines end at. */
export function occurrences(file: string[], lines: string[]): number {
  let n = 0;
  for (let at = lines.length; at <= file.length; at += 1) {
    if (endsAt(file, at, lines)) n += 1;
  }
  return n;
}

/**
 * Splits the added lines into covered, excused and failed. `source` gives a file's lines as
 * they are now (`run` reads the working tree), which a line-text entry is compared against.
 *
 * What it can't see: a line is excused by its own text and the lines above it, so an uncovered
 * line that is an exact copy of an excused one (same text, same lines above) in a file that still
 * holds at most N of them is accepted; and an entry kept after its line was rewritten into a
 * different line is simply stale, reported as unused. Neither a covered copy nor a moved line
 * changes the count.
 */
export function judge(
  added: AddedLine[],
  coverage: Coverage,
  exclusions: Exclusion[],
  source: Source = () => undefined,
  notes: string[] = [],
): Report {
  const matchers = exclusions.map((e) => ({ e, re: globToRegExp(e.glob) }));
  const report: Report = {
    uncovered: [],
    covered: 0,
    excluded: 0,
    notMeasured: [],
  };
  const unmeasured = new Set<string>();
  for (const a of added) {
    const lines = coverage.get(a.path);
    if (!lines) {
      unmeasured.add(a.path);
      continue;
    }
    const hits = lines.get(a.line);
    if (hits === undefined) continue; // not an executable line
    if (hits > 0) {
      report.covered += 1;
      continue;
    }
    const file = source(a.path);
    if (file && insideTracingCall(file, a.line)) continue; // reads unrun though the log shows it
    const hit = matchers.find(({ e, re }) => {
      if (!re.test(a.path)) return false;
      if (e.lines === "*") return true;
      const lines = file ?? (e.lines.length === 1 ? [a.text] : undefined);
      // Without the file only a one-line entry can be checked, against the added line itself.
      const at = file ? a.line : 1;
      if (!lines || !endsAt(lines, at, e.lines)) return false;
      const n = occurrences(lines, e.lines);
      if (n > e.max) {
        notes.push(
          `exclusion "${e.glob} | ${e.needle}" allows ${e.max} place(s) in a file, ${a.path} has ${n}: it excuses nothing there until the count is checked and raised`,
        );
        return false;
      }
      return true;
    });
    if (hit) {
      hit.e.used = true;
      report.excluded += 1;
    } else report.uncovered.push(a);
  }
  report.notMeasured = [...unmeasured].sort();
  return report;
}

/** The opening line of a `tracing` macro call whose arguments continue on the next lines. */
const TRACING_OPEN =
  /\b(?:tracing::)?(?:trace|debug|info|warn|error|event|span)!\s*\(/;

/** How far above a line the opener of its macro call may stand. */
const TRACING_REACH = 40;

/** Net open parentheses of a line, with string literals and a trailing `//` comment left out. */
function parenDepth(line: string): number {
  const bare = line
    .replace(/"(?:[^"\\]|\\.)*"/g, '""')
    .replace(/'(?:[^'\\]|\\.)'/g, "''")
    .replace(/\/\/.*$/, "");
  let d = 0;
  for (const c of bare) {
    if (c === "(") d += 1;
    else if (c === ")") d -= 1;
  }
  return d;
}

/**
 * True when 1-based `line` of `file` continues a multi-line `tracing` macro call (`info!(`, `tracing::warn!(`, ...):
 * a field or message line, or the closing `);`, but never the opener. llvm-cov counts such argument lines
 * as unrun even when the log shows the event (a reconcile log call's fields stayed at 0 while the test read
 * the logged counts), so judging them only makes a worker write an exclusion for a line that did run. The
 * opener line itself is judged, so an event that never fires still fails. It can't see: an argument
 * with a side effect (a call that only that field runs) shares the exemption.
 */
export function insideTracingCall(file: string[], line: number): boolean {
  let depth = 0;
  for (let n = line - 1; n >= 1 && n >= line - TRACING_REACH; n -= 1) {
    const text = file[n - 1] ?? "";
    // Walking up, `depth` is the open parentheses the lines below `n` (up to the line before `line`) hold.
    const d = parenDepth(text);
    if (TRACING_OPEN.test(text) && d + depth > 0) return true;
    depth += d;
    // A statement boundary above the line ends the search: the line is not inside a call.
    if (/[;{}]\s*$/.test(text.replace(/\/\/.*$/, "").trimEnd()) && d <= 0)
      return false;
  }
  return false;
}

/** A test attribute line: `#[test]`, `#[tokio::test]`, `#[tokio::test(flavor = "...")]`, `#[rstest]`. */
const TEST_ATTRIBUTE = /^\s*#\[(?:[\w:]+::)?(?:test|rstest)\b/;

/**
 * Added test functions that the default and `ci` nextest profiles skip (`.config/nextest.toml`:
 * `not (test(/(^|::)vm_/) | binary(/^vm_/))`) without being VM tests: a test in a `src/` file whose module
 * path has a segment starting `vm_` (a folder, or the file's own name) never runs in the coverage run, so it
 * covers nothing and fails no CI job (a `vm_support::kit::tests` test once sat there and never ran). A test whose own name
 * starts `vm_` is a VM test on purpose (STANDARDS.md, "VM tests") and `tests/vm_*.rs` is a VM binary; both pass.
 * It can't see: an inline `mod vm_x { #[test] ... }` inside a file whose path has no such segment.
 */
export function skippedVmTests(
  added: AddedLine[],
  source: Source,
): AddedLine[] {
  return added.filter((a) => {
    if (!a.path.endsWith(".rs") || !TEST_ATTRIBUTE.test(a.text)) return false;
    const segments = a.path.split("/");
    const src = segments.indexOf("src");
    if (src < 0) return false;
    const modules = segments.slice(src + 1).map((s) => s.replace(/\.rs$/, ""));
    if (!modules.some((m) => m.startsWith("vm_"))) return false;
    const file = source(a.path) ?? [];
    for (let n = a.line; n < Math.min(file.length, a.line + 6); n += 1) {
      const fn = /\bfn\s+(\w+)/.exec(file[n] ?? "");
      if (fn) return !fn[1]?.startsWith("vm_");
    }
    return true;
  });
}

/**
 * True only when the report measured at least one line of `first..last` and every measured line
 * ran. The whole span is judged, not its last line: a closing brace runs whenever the block is
 * entered, and a branch that races (which side of a select finishes first) is the line inside it.
 */
function ranEveryExecutableLine(
  hits: Map<number, number> | undefined,
  first: number,
  last: number,
): boolean {
  let measured = 0;
  for (let n = first; n <= last; n += 1) {
    const h = hits?.get(n);
    if (h === undefined) continue;
    if (h === 0) return false;
    measured += 1;
  }
  return measured > 0;
}

/** The highest count per line over several reports: a line any run executed counts as executed. */
export function mergeCoverage(reports: Coverage[]): Coverage {
  const out: Coverage = new Map();
  for (const r of reports) {
    for (const [file, lines] of r) {
      const into = out.get(file) ?? new Map<number, number>();
      out.set(file, into);
      for (const [no, hits] of lines) {
        into.set(no, Math.max(into.get(no) ?? 0, hits));
      }
    }
  }
  return out;
}

/** An entry that excuses nothing any more, and why. */
export interface StaleEntry {
  entry: Exclusion;
  why: string;
  /**
   * Text gone: always fails, the same in every run. "A test ran it": fails only when two or more reports were
   * given and all of them measured every line covered; one report only notes it, since a racy line reads
   * covered in one run and not in the next.
   */
  fails: boolean;
}

/**
 * The entries that excuse nothing in the tree as it is now, whatever the diff touches:
 * - no file under the path glob exists, or (for a line-text entry) none of them holds the entry's lines any more;
 * - every place the text sits at is a line that EVERY given report measured as executed (a test now
 *   reaches it, so the excuse is a reason that rotted). One report cannot tell a rotted excuse from a
 *   racy line that happened to run, so with one report this is a note (`fails` false); with several
 *   (the reports of N separate runs) one report that misses a line keeps the entry, whatever the
 *   order or the number of reports that hit it, so a timing path never flips the verdict.
 * A file the report does not know is only checked for the text (another language's or another crate's
 * run, `cfg` code compiled out): "covered" is judged where a measurement exists, never guessed. A line
 * the report lists as not executable is left alone, since code compiled out of this run reads that way.
 * - the glob names more than one file (an entry excuses one file; a second file is a second, separate reason);
 * - none of the files it names is in any report of the run (`exts` limits this to the run's own languages):
 *   a line outside the report is never measured, so it cannot fail and the entry excuses nothing. A file
 *   the report lists with no executable line still counts as known. A report of some crates only
 *   (`whole` false, the `--partial` option) makes this a note: a file of another crate is not in it.
 * `files` are the repository paths to match globs against.
 */
export function staleExclusions(
  exclusions: Exclusion[],
  files: string[],
  coverage: Coverage | Coverage[],
  source: Source,
  exts?: string[],
  whole = true,
): StaleEntry[] {
  const reports = Array.isArray(coverage) ? coverage : [coverage];
  const out: StaleEntry[] = [];
  for (const e of exclusions) {
    const re = globToRegExp(e.glob);
    const matched = files.filter((f) => re.test(f));
    if (matched.length === 0) {
      out.push({ entry: e, why: "no file matches its path glob", fails: true });
      continue;
    }
    const mine = exts
      ? matched.filter((f) => exts.some((x) => f.endsWith(x)))
      : matched;
    if (mine.length > 1) {
      out.push({
        entry: e,
        why: `its path glob matches ${mine.length} files (${mine.slice(0, 3).join(", ")}${mine.length > 3 ? ", ..." : ""}); name the one file`,
        fails: true,
      });
      continue;
    }
    if (
      mine.length === 1 &&
      reports.length > 0 &&
      !reports.some((r) => r.has(mine[0] as string))
    ) {
      out.push({
        entry: e,
        why: `no coverage report lists ${mine[0]}, so its lines are never measured and cannot fail`,
        fails: whole,
      });
      continue;
    }
    if (e.lines === "*") continue;
    const lines = e.lines;
    let present = false;
    let alive = false;
    for (const f of matched) {
      const text = source(f);
      if (!text) continue;
      for (let at = lines.length; at <= text.length; at += 1) {
        if (!endsAt(text, at, lines)) continue;
        present = true;
        const first = at - lines.length + 1;
        if (
          !reports.every((r) => ranEveryExecutableLine(r.get(f), first, at))
        ) {
          alive = true;
        }
      }
    }
    if (!present) {
      out.push({
        entry: e,
        why: "no file under its path glob holds its text any more",
        fails: true,
      });
    } else if (!alive) {
      out.push({
        entry: e,
        why:
          reports.length > 1
            ? `a test ran every line it excuses in all ${reports.length} reports`
            : "a test now runs every line it excuses",
        fails: reports.length > 1,
      });
    }
  }
  return out;
}

/** One stale entry as the gate prints it: the exclusion file and line, then the entry. */
export function staleMessage(s: StaleEntry): string {
  const at = s.entry.file
    ? `${s.entry.file}:${s.entry.no ?? "?"}`
    : `line ${s.entry.no ?? "?"}`;
  return `${at}: stale exclusion "${s.entry.glob} | ${s.entry.needle}": ${s.why}; delete the entry`;
}

/**
 * The exclusion entries as a gate reads them, from a file or from a folder. A file is sorted and every
 * entry valid. A folder holds one `<name>.txt` per crate (`ui.txt` for the SPA): each file is checked
 * like a file, and every path glob in it must start with its own prefix (`crates/<name>/`, `ui/`), so
 * two pull requests that touch different crates edit different files and never conflict.
 */
export function readExclusions(path: string): Exclusion[] {
  if (!statSync(path).isDirectory()) {
    const entries = readExclusionFile(path);
    for (const e of entries) e.file = path;
    return entries;
  }
  const out: Exclusion[] = [];
  for (const name of readdirSync(path)
    .filter((n) => n.endsWith(".txt"))
    .sort()) {
    const file = join(path, name);
    try {
      const entries = readExclusionFile(file);
      for (const e of entries) e.file = file;
      const prefix = exclusionPrefix(name.slice(0, -".txt".length));
      const stray = entries.find((e) => !e.glob.startsWith(prefix));
      if (stray) {
        throw new Error(
          `"${stray.glob}" is not under ${prefix}: put the entry in the file of its own crate`,
        );
      }
      out.push(...entries);
    } catch (e) {
      throw new Error(`${file}: ${(e as Error).message}`, { cause: e });
    }
  }
  return out;
}

/** The path prefix every glob of the folder's `<stem>.txt` starts with. */
export function exclusionPrefix(stem: string): string {
  return stem === "ui" ? "ui/" : `crates/${stem}/`;
}

function readExclusionFile(file: string): Exclusion[] {
  const text = readFileSync(file, "utf8");
  const bad = exclusionOrderError(text);
  if (bad) throw new Error(bad);
  return parseExclusions(text);
}

/** The environment without the variables a git hook exports, which would override `cwd`. */
export function cleanGitEnv(
  env: NodeJS.ProcessEnv = process.env,
): NodeJS.ProcessEnv {
  const out = { ...env };
  for (const k of ["GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE", "GIT_PREFIX"])
    delete out[k];
  return out;
}

export function git(args: string[], cwd: string): string {
  return execFileSync("git", args, {
    env: cleanGitEnv(),
    cwd,
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
}

export interface Options {
  base: string;
  lcov: string;
  exts: string[];
  prefix: string;
  exclusions?: string | undefined;
  label: string;
  /** The report is of some crates only (the fast gate): a file it lacks may be in another crate's run. */
  partial?: boolean | undefined;
}

function parseArgs(argv: string[]): Options {
  const get = (name: string) => {
    const i = argv.indexOf(`--${name}`);
    return i >= 0 ? argv[i + 1] : undefined;
  };
  const base = get("base");
  const lcov = get("lcov");
  const exts = get("exts");
  if (!base || !lcov || !exts) {
    throw new Error(
      "usage: diff-coverage.ts --base <rev> --lcov <file>[,<file>...] --exts .rs[,.ts] [--prefix dir/] [--exclusions file] [--label name] [--partial]",
    );
  }
  return {
    base,
    lcov,
    exts: exts.split(","),
    prefix: get("prefix") ?? "",
    exclusions: get("exclusions"),
    label: get("label") ?? "diff-coverage",
    partial: argv.includes("--partial"),
  };
}

export function run(opts: Options, cwd: string = process.cwd()): number {
  const repoRoot = git(["rev-parse", "--show-toplevel"], cwd).trim();
  const lcovs = opts.lcov.split(",");
  const missing = lcovs.find((f) => !existsSync(f));
  if (missing !== undefined) {
    console.error(
      `${opts.label}: ${missing} not found; run the coverage gate first`,
    );
    return 1;
  }
  const diff = git(
    [
      "diff",
      "-U0",
      "--no-color",
      "--no-ext-diff",
      "--no-renames",
      opts.base,
      "--",
    ],
    repoRoot,
  );
  const moved = movedLines(diff);
  const changed = parseDiff(diff).filter(
    (a) =>
      a.path.startsWith(opts.prefix) &&
      opts.exts.some((x) => a.path.endsWith(x)),
  );
  const added = changed.filter((a) => !moved.has(`${a.path}:${a.line}`));
  if (added.length < changed.length) {
    console.log(
      `${opts.label}: note: ${changed.length - added.length} added line(s) only moved (the diff removes the same lines elsewhere) and are not judged`,
    );
  }
  const reports = lcovs.map((f) =>
    parseLcov(readFileSync(f, "utf8"), repoRoot, opts.prefix),
  );
  const coverage = mergeCoverage(reports);
  const exclusions = opts.exclusions ? readExclusions(opts.exclusions) : [];
  const cache = new Map<string, string[] | undefined>();
  const source: Source = (path) => {
    if (!cache.has(path)) {
      const file = resolve(repoRoot, path);
      cache.set(
        path,
        existsSync(file)
          ? readFileSync(file, "utf8").split(/\r?\n/)
          : undefined,
      );
    }
    return cache.get(path);
  };
  const notes: string[] = [];
  const stale = staleExclusions(
    exclusions,
    git(["ls-files"], repoRoot).split("\n").filter(Boolean).map(posix),
    reports,
    source,
    opts.exts,
    opts.partial !== true,
  );
  const report = judge(added, coverage, exclusions, source, notes);
  const skipped = skippedVmTests(added, source);
  for (const n of new Set(notes)) console.log(`${opts.label}: note: ${n}`);
  if (report.notMeasured.length > 0) {
    console.log(
      `${opts.label}: not in the coverage report (not measured): ${report.notMeasured.join(", ")}`,
    );
  }
  for (const e of exclusions.filter((x) => !x.used)) {
    console.log(
      `${opts.label}: note: exclusion "${e.glob} | ${e.needle}" matched nothing in this diff`,
    );
  }
  const failing = stale.filter((s) => s.fails);
  for (const s of stale.filter((x) => !x.fails)) {
    console.log(`${opts.label}: note: ${staleMessage(s)}`);
  }
  if (failing.length > 0) {
    console.error(
      `${opts.label}: ${failing.length} stale exclusion(s); an excuse that excuses nothing fails the gate:`,
    );
    for (const s of failing) console.error(`  ${staleMessage(s)}`);
  }
  if (report.uncovered.length > 0) {
    console.error(
      `${opts.label}: ${report.uncovered.length} added or changed line(s) never ran in a test:`,
    );
    for (const u of report.uncovered)
      console.error(`  ${u.path}:${u.line}: ${u.text.trim()}`);
    console.error(
      `  Cover them, or list them with a reason in the exclusion file (reviewed like code).`,
    );
  }
  if (skipped.length > 0) {
    console.error(
      `${opts.label}: ${skipped.length} added test(s) sit in a module whose path has a vm_ segment; the default and ci nextest profiles skip them, so they never run and cover nothing:`,
    );
    for (const u of skipped) console.error(`  ${u.path}:${u.line}`);
    console.error(
      `  Move them out of the vm_ module (a test file at the crate root works), or name each test vm_* if it is a VM test.`,
    );
  }
  if (failing.length > 0 || report.uncovered.length > 0 || skipped.length > 0) {
    // Last line of the output, so a failure never hides among the notes above it in a CI log.
    console.error(
      `${opts.label} FAILED: ${report.uncovered.length} uncovered line(s), ${failing.length} stale exclusion(s); details above`,
    );
    return 1;
  }
  console.log(
    `${opts.label} ok: ${report.covered} changed executable line(s) covered, ${report.excluded} excluded, since ${opts.base.slice(0, 10)}`,
  );
  return 0;
}

/** The gate as the command line calls it: the arguments in, the exit code out. */
export function runFromArgs(argv: string[]): number {
  return run(parseArgs(argv));
}

runCli(import.meta.filename, runFromArgs, "diff-coverage");
