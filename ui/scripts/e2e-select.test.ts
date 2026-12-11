// SPDX-License-Identifier: AGPL-3.0-or-later
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { copyPhrases, run, selectSpecs } from "./e2e-select.ts";

/** One file's part of a `git diff -U0 --relative`, with `lines` as the hunk body. */
const file = (path: string, lines: string[], to = `b/${path}`) =>
  `diff --git a/${path} b/${path}\nindex 1..2 100644\n--- a/${path}\n+++ ${to}\n@@ -1,2 +1,2 @@\n${lines.join("\n")}\n`;

const keptLogins = `test("none kept", async ({ page }) => {
  await expect(section(page)).toContainText(
    "Puddle keeps no logins for this workspace.",
  );
});`;

const settings = `test("memory", async ({ page }) => {
  await expect(page.getByText(/A change applies at the next restart/)).toBeVisible();
});`;

describe("copyPhrases", () => {
  it("keeps string, template and regex literals of five characters or more", () => {
    expect(
      copyPhrases(
        'const a = "Save"; const b = `A longer   sentence here`; const c = /Applies at the next start\\./i;',
      ),
    ).toEqual(["a longer sentence here", "applies at the next start."]);
    expect(copyPhrases('const a = "None."; const b = "Save";')).toEqual([
      "none.",
    ]);
  });

  it("splits a regex at its metacharacters and drops the short runs", () => {
    expect(
      copyPhrases(
        "const r = /Uses (\\d+) cores? on this computer|none at all/;",
      ),
    ).toEqual(["cores", "on this computer", "none at all"]);
  });

  it("ignores a template with substitutions", () => {
    expect(
      copyPhrases("const t = `Workspace ${name} is running now`;"),
    ).toEqual([]);
  });
});

describe("selectSpecs", () => {
  const specs = {
    "e2e/kept-logins.spec.ts": keptLogins,
    "e2e/workspaces-settings.spec.ts": settings,
    "e2e/workspaces-wrapping.spec.ts": "test('wraps nothing', () => {});",
    "e2e/other.spec.ts":
      'test("other", () => { expect("Something else entirely"); });',
  };

  it("picks the specs that assert copy the change removed (#2234: Settings texts cut short)", () => {
    const diff =
      file("src/lib/components/KeptLoginsList.svelte", [
        "-      Puddle keeps no logins for this workspace. A login made inside it appears",
        "-      here.",
        "+      None.",
      ]) +
      file("src/routes/workspaces/[id]/settings/memory.ts", [
        '-  hint: "A change applies at the next restart.",',
        '+  hint: "Applies at the next start.",',
      ]);
    expect(
      selectSpecs(diff, specs, "None. Applies at the next start."),
    ).toEqual([
      {
        spec: "e2e/kept-logins.spec.ts",
        reason:
          'it asserts copy the change removes: "puddle keeps no logins for this workspace."',
      },
      {
        spec: "e2e/workspaces-settings.spec.ts",
        reason:
          'it asserts copy the change removes: "a change applies at the next restart"',
      },
      {
        spec: "e2e/workspaces-wrapping.spec.ts",
        reason: "the change edits markup or styles",
      },
    ]);
  });

  it("finds copy that markup and line breaks split", () => {
    const diff = file("src/lib/Kept.svelte", [
      "-  <p>Puddle keeps <strong>no",
      "-  logins</strong> for this workspace.</p>",
    ]);
    expect(selectSpecs(diff, specs, "").map((p) => p.spec)).toEqual([
      "e2e/kept-logins.spec.ts",
      "e2e/workspaces-wrapping.spec.ts",
    ]);
  });

  it("skips copy the app still has, moved or elsewhere", () => {
    const diff = file("src/lib/Kept.ts", [
      '-  "Puddle keeps no logins for this workspace."',
    ]);
    expect(
      selectSpecs(
        diff,
        specs,
        "x = 'Puddle keeps no logins for this workspace.'",
      ),
    ).toEqual([]);
  });

  it("skips copy removed from a unit test, not from the app", () => {
    const diff = file("src/lib/Kept.test.ts", [
      '-  "Puddle keeps no logins for this workspace."',
    ]);
    expect(selectSpecs(diff, specs, "")).toEqual([]);
  });

  it("picks the wrapping specs when markup or styles change (#2228, #2184: create form)", () => {
    const diff = file("src/lib/components/CreateWorkspaceForm.svelte", [
      "+  <dd>{digest}</dd>",
    ]);
    expect(selectSpecs(diff, specs, "")).toEqual([
      {
        spec: "e2e/workspaces-wrapping.spec.ts",
        reason: "the change edits markup or styles",
      },
    ]);
  });

  it("picks the specs the change edits, and not a deleted one", () => {
    const diff =
      file("e2e/other.spec.ts", ['+  expect("new")']) +
      file("e2e/gone.spec.ts", ['-  expect("old")'], "/dev/null");
    expect(selectSpecs(diff, specs, "")).toEqual([
      { spec: "e2e/other.spec.ts", reason: "the change edits it" },
    ]);
  });

  it("keeps only the edited specs with touchedOnly (the merge queue run)", () => {
    const diff =
      file("e2e/other.spec.ts", ['+  expect("new")']) +
      file("src/lib/Kept.svelte", [
        "-  Puddle keeps no logins for this workspace.",
      ]);
    expect(selectSpecs(diff, specs, "", true).map((p) => p.spec)).toEqual([
      "e2e/other.spec.ts",
    ]);
  });

  it("does not read a removed line that starts with dashes as a file header", () => {
    const diff = file("src/app.css", [
      "--- Puddle keeps no logins for this workspace.",
    ]);
    expect(selectSpecs(diff, specs, "").map((p) => p.spec)).toContain(
      "e2e/kept-logins.spec.ts",
    );
  });
});

describe("run", () => {
  let root = "";
  afterEach(() => {
    rmSync(root, { recursive: true, force: true });
    vi.restoreAllMocks();
  });

  it("reads the specs and the app under the root and prints the picks", () => {
    root = mkdtempSync(join(tmpdir(), "e2e-select-"));
    mkdirSync(join(root, "e2e"));
    mkdirSync(join(root, "src/lib"), { recursive: true });
    writeFileSync(join(root, "e2e/kept-logins.spec.ts"), keptLogins);
    writeFileSync(
      join(root, "e2e/support.ts"),
      '"Puddle keeps no logins for this workspace."',
    );
    writeFileSync(join(root, "src/lib/Kept.svelte"), "<p>None.</p>");
    writeFileSync(
      join(root, "src/lib/Kept.test.ts"),
      '"Puddle keeps no logins for this workspace."',
    );
    const out: string[] = [];
    const err: string[] = [];
    vi.spyOn(console, "log").mockImplementation(
      (m: string) => void out.push(m),
    );
    vi.spyOn(console, "error").mockImplementation(
      (m: string) => void err.push(m),
    );
    const diff = file("src/lib/Kept.svelte", [
      "-<p>Puddle keeps no logins for this workspace.</p>",
      "+<p>None.</p>",
    ]);
    writeFileSync(join(root, "change.diff"), diff);
    expect(run(["--root", root, "--diff", join(root, "change.diff")])).toBe(0);
    expect(out).toEqual(["e2e/kept-logins.spec.ts"]);
    expect(err).toEqual([
      'e2e-select: e2e/kept-logins.spec.ts: it asserts copy the change removes: "puddle keeps no logins for this workspace."',
    ]);
  });

  it("asks for the diff", () => {
    expect(() => run([])).toThrow("--diff <file> is required");
  });
});
