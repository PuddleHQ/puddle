// SPDX-License-Identifier: AGPL-3.0-or-later
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { ESLint } from "eslint";
import tsParser from "@typescript-eslint/parser";
import { describe, expect, it } from "vitest";
import { e2eExpectAwait } from "../eslint.e2e.js";

const original = readFileSync(
  resolve(
    import.meta.dirname,
    "../../scripts/flake-fixtures/o2-expect-await.bad.ts.txt",
  ),
  "utf8",
);

// One instance for the file, holding the e2e block `eslint.config.js` also uses and the TypeScript parser.
// The full config also loads the Svelte compiler and every plugin: 1 s idle, 14 s with the CPUs oversubscribed
// four times, and a 30 s hook timed out on the CI host. This one costs about half of that. The load is
// CPU work that no test is about, so it happens at import (the parser) and in the warm-up below, where the
// runner sets no bar; each test then times only the lint, 1 to 60 ms. The last test checks that the config
// still includes the block.
const eslint = new ESLint({
  cwd: resolve(import.meta.dirname, ".."),
  overrideConfigFile: true,
  overrideConfig: [{ languageOptions: { parser: tsParser } }, e2eExpectAwait],
});

// What `npm run lint` says about `source` as if it sat in ui/e2e.
async function lint(source: string) {
  const [result] = await eslint.lintText(
    `test("x", async ({ page }) => {\n${source}\n});\n`,
    { filePath: resolve(import.meta.dirname, "../e2e/probe.spec.ts") },
  );
  return result?.messages ?? [];
}

await lint("");

describe("the e2e rule against a read held in a variable and a poll for an absence", () => {
  const found = async (source: string) =>
    (await lint(source)).filter((m) => m.ruleId === "e2e/awaited-read");

  it("flags expect(x) of a value read with const x = await, but not a web-first matcher on a locator", async () => {
    const hits = await found(
      `const text = await read(page);\nexpect(text).toBe("a");\nexpect(text).not.toContain("b");\nconst row = await open(page);\nawait expect(row).toHaveCount(1);\nconst fixed = 3;\nexpect(fixed).toBe(3);`,
    );
    expect(hits.map((m) => m.line)).toEqual([3, 4]);
    expect(hits[0]?.message).toContain("staysEqual");
  });

  it("flags a poll that ends in toBe(false) or toEqual([]), and names the helper", async () => {
    const hits = await found(
      `await expect.poll(() => written(page)).toBe(false);\nawait expect.poll(() => listed(page)).toEqual([]);\nawait expect.poll(() => listed(page)).toEqual([1]);\nawait expect.poll(() => written(page)).toBe(true);`,
    );
    expect(hits.map((m) => m.line)).toEqual([2, 3]);
    expect(hits[0]?.message).toContain("staysFalse");
  });

  it("passes the stays helpers and a poll waiting for a removal that says so", async () => {
    const hits = await found(
      `await staysFalse(page, () => written(page));\n// eslint-disable-next-line e2e/awaited-read -- waits for the removal\nawait expect.poll(() => written(page)).toBe(false);`,
    );
    expect(hits).toEqual([]);
  });
});

describe("the e2e rule against a read asserted once", () => {
  it("flags both awaited reads of the original code and names the fix", async () => {
    const found = (await lint(original)).filter(
      (m) => m.ruleId === "no-restricted-syntax",
    );
    expect(found.map((m) => m.severity)).toEqual([2, 2]); // errors: `npm run lint` fails
    expect(found[0]?.message).toContain("expect.poll");
    expect(found[0]?.message).toContain("web-first assertion");
  });

  it("flags an await inside the argument, not one inside a function passed to expect", async () => {
    const found = (
      await lint(
        `expect((await read(page)).field).toBe(1);\nawait expect(async () => { await settle(); }).toPass();`,
      )
    ).filter((m) => m.ruleId === "no-restricted-syntax");
    expect(found.map((m) => m.line)).toEqual([2]);
  });

  it("passes the polling form and a one-shot with a written reason", async () => {
    const fixed = `await expect.poll(() => spaceFour(page)).toBeLessThan(roomy);
// eslint-disable-next-line no-restricted-syntax -- the data is held, so the read cannot move
expect(await measure(page, "main select")).toBeNull();`;
    expect(
      (await lint(fixed)).filter((m) => m.ruleId === "no-restricted-syntax"),
    ).toEqual([]);
  });

  it("does not apply outside the e2e specs", async () => {
    const [result] = await eslint.lintText(
      `expect(await read(page)).toBe(1);\n`,
      {
        filePath: resolve(import.meta.dirname, "../src/lib/probe.ts"),
      },
    );
    expect(
      result?.messages.filter((m) => m.ruleId === "no-restricted-syntax"),
    ).toEqual([]);
  });

  it("is the block that npm run lint uses", () => {
    const config = readFileSync(
      resolve(import.meta.dirname, "../eslint.config.js"),
      "utf8",
    );
    expect(config).toMatch(/^ {2}e2eExpectAwait,$/m);
  });
});
