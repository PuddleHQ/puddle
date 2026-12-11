// SPDX-License-Identifier: AGPL-3.0-or-later
// The end-to-end specs the light CI's UI unit tier runs for a change (.github/workflows/ci-unit-ui.yml).
// The full set runs only on the push to develop, so a change must run here every spec it can break by
// itself: the specs it edits, the specs that assert copy it removes, and the wrapping specs when it
// changes markup or styles. On 2026-12-10 four changes merged red without these (T-3328): shortened
// Settings copy left two specs asserting the old text, and two create form changes broke the wrapping check.
//
// Reads `git diff --relative -U0 <base> HEAD -- src e2e` (run in ui/) from `--diff <file>`, prints the specs
// to run on stdout (space-separated, relative to ui/) and why each one was picked on stderr. `--touched-only` keeps only
// the specs the diff edits (the merge queue run: the pull request run already ran the rest).
import { readdirSync, readFileSync } from "node:fs";
import { parseArgs } from "node:util";
import ts from "typescript";
import { runCli } from "./cli.ts";

export type Pick = { spec: string; reason: string };

/**
 * Shortest literal that counts. A literal picks its spec only when the change removes it and the app no longer
 * has it anywhere, so short ones rarely pick by accident: replayed on the 40 newest changes to ui/src (2026-12-11),
 * 5 picked one spec more than 12 did ("api/services/web").
 */
export const MIN_COPY = 5;

/** The specs that walk screens for broken words and wrapped buttons. */
const LAYOUT_SPEC = /wrapping\.spec\.ts$/;

/** A changed file whose markup or styles can change how text wraps. */
const LAYOUT_SOURCE = /^src\/.*\.(svelte|css)$/;

/** App code, not a test of it. */
const APP_SOURCE = /^src\/.*(?<!\.test\.ts|\.spec\.ts)$/;

const normalise = (text: string) =>
  text
    .replace(/<[^>]*>/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .toLowerCase();

/** The plain-text runs of a regular expression body: metacharacters split it, escaped punctuation is kept. */
function regexRuns(body: string): string[] {
  return body
    .replace(
      /\\([^A-Za-z0-9])|\\[A-Za-z0-9]|[.*+?()[\]{}|^$]/g,
      (_, kept?: string) => kept ?? "\0",
    )
    .split("\0");
}

/** The text a spec can assert: its string, template and regex literals of at least MIN_COPY characters. */
export function copyPhrases(source: string): string[] {
  const file = ts.createSourceFile("spec.ts", source, ts.ScriptTarget.Latest);
  const found = new Set<string>();
  const visit = (node: ts.Node) => {
    let texts: string[] = [];
    if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
      texts = [node.text];
    } else if (node.kind === ts.SyntaxKind.RegularExpressionLiteral) {
      const literal = (node as ts.RegularExpressionLiteral).text;
      texts = regexRuns(literal.slice(1, literal.lastIndexOf("/")));
    }
    for (const text of texts.map(normalise)) {
      if (text.length >= MIN_COPY) found.add(text);
    }
    ts.forEachChild(node, visit);
  };
  visit(file);
  return [...found];
}

type Diff = {
  /** Spec files (under e2e/) the diff adds or edits. */
  touched: Set<string>;
  /** Removed app text, each run of consecutive removed lines joined, normalised. */
  removed: string;
  /** The diff changes a .svelte or .css file under src/. */
  layout: boolean;
};

/** Reads a `git diff -U0` taken in ui/ with `--relative` (paths `a/src/...`, `b/e2e/...`). */
export function parseDiff(diff: string): Diff {
  const touched = new Set<string>();
  const removed: string[] = [];
  let layout = false;
  let path = "";
  let block: string[] = [];
  let header = false;
  const flush = () => {
    if (block.length) removed.push(normalise(block.join(" ")));
    block = [];
  };
  for (const line of diff.split("\n")) {
    if (line.startsWith("diff --git ")) {
      flush();
      header = true;
      path = line.slice(line.lastIndexOf(" b/") + 3);
      if (LAYOUT_SOURCE.test(path)) layout = true;
    } else if (header) {
      if (line.startsWith("+++ b/e2e/") && line.endsWith(".spec.ts"))
        touched.add(line.slice(6));
      if (line.startsWith("@@")) header = false;
    } else if (line.startsWith("-") && APP_SOURCE.test(path)) {
      block.push(line.slice(1));
    } else {
      flush();
    }
  }
  flush();
  return { touched, removed: removed.join("\n"), layout };
}

/**
 * The specs to run for `diff`, given every spec's source by path (`e2e/<name>.spec.ts`) and the app's
 * source after the change (all of it, any order): copy counts as removed only when the diff removes it
 * and the app no longer has it anywhere.
 */
export function selectSpecs(
  diff: string,
  specs: Record<string, string>,
  app: string,
  touchedOnly = false,
): Pick[] {
  const d = parseDiff(diff);
  const now = normalise(app);
  const picks: Pick[] = [];
  for (const [spec, source] of Object.entries(specs).sort()) {
    if (d.touched.has(spec)) {
      picks.push({ spec, reason: "the change edits it" });
      continue;
    }
    if (touchedOnly) continue;
    const stale = copyPhrases(source).find(
      (p) => d.removed.includes(p) && !now.includes(p),
    );
    if (stale !== undefined) {
      picks.push({
        spec,
        reason: `it asserts copy the change removes: "${stale}"`,
      });
    } else if (d.layout && LAYOUT_SPEC.test(spec)) {
      picks.push({ spec, reason: "the change edits markup or styles" });
    }
  }
  return picks;
}

const read = (root: string, dir: string, keep: (path: string) => boolean) =>
  readdirSync(`${root}/${dir}`, { recursive: true, encoding: "utf8" })
    .map((name) => `${dir}/${name}`)
    .filter(keep)
    .map((path) => [path, readFileSync(`${root}/${path}`, "utf8")] as const);

/**
 * `--diff <file>` (the `git diff -U0 --relative` of the change), `--root <dir>` (ui/, default the
 * current directory), `--touched-only`. Prints the specs to run.
 */
export function run(argv: string[]): number {
  const { values } = parseArgs({
    args: argv,
    options: {
      diff: { type: "string" },
      root: { type: "string", default: "." },
      "touched-only": { type: "boolean", default: false },
    },
  });
  if (values.diff === undefined) throw new Error("--diff <file> is required");
  const root = values.root;
  const specs = Object.fromEntries(
    read(root, "e2e", (p) => p.endsWith(".spec.ts")),
  );
  const app = read(
    root,
    "src",
    (p) => APP_SOURCE.test(p) && /\.(svelte|ts|js|css|html)$/.test(p),
  )
    .map(([, text]) => text)
    .join("\n");
  const diff = readFileSync(values.diff, "utf8");
  const picks = selectSpecs(diff, specs, app, values["touched-only"]);
  for (const p of picks) console.error(`e2e-select: ${p.spec}: ${p.reason}`);
  console.log(picks.map((p) => p.spec).join(" "));
  return 0;
}

runCli(import.meta.filename, run, "e2e-select");
