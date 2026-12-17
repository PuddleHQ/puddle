// SPDX-License-Identifier: AGPL-3.0-or-later
// Word budget gate: the helper words a page shows (hints, descriptions, notes) at 1280 x 800 may
// not grow past its entry in `word-budget.json` (see `word-budget.ts` for the margin). Lowering a
// budget after a cut is a plain edit of the file. To (re)measure every page, run with
// `PUDDLE_WORD_BUDGET_WRITE=1`: the spec then asserts nothing and writes `word-budget-out/*.json`.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "./fixture";
import { PAGES } from "./routes";
import { verdict } from "./word-budget";

const OUT = resolve(import.meta.dirname, "..", "word-budget-out");
const WRITE = process.env["PUDDLE_WORD_BUDGET_WRITE"] === "1";
const WELCOME_SCENARIO = "first-run";
const budgets: Record<string, number> = JSON.parse(
  readFileSync(resolve(import.meta.dirname, "word-budget.json"), "utf8"),
);

// skip-ok: a platform fact, the reason is the message below
test.skip(
  ({ browserName }) => browserName !== "chromium",
  "word counts are measured on Chromium only",
);

for (const [key, entry] of Object.entries(PAGES)) {
  test(`helper words on ${key}`, async ({ page, backend }) => {
    test.setTimeout(90_000);
    const scenario =
      entry.scenario ??
      (key.startsWith("/welcome") ? WELCOME_SCENARIO : "lived-in");
    await backend.control.reset(scenario);
    await backend.installClock(page);
    await backend.signIn(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(entry.path);
    await expect(page.locator("h1").first()).toBeVisible();
    const main = page.locator("#main");
    await expect(
      main.getByText(/^Loading/).locator("visible=true"),
    ).toHaveCount(0);
    const content = entry.content?.(main);
    if (content) {
      await content
        .first()
        .waitFor({ state: "visible", timeout: 10_000 })
        .catch(() => undefined);
    }
    await page.waitForTimeout(500);
    const helper = await page.evaluate(
      (): { words: number; text: string[] } => {
        const HELPER =
          ".hint, .desc, .muted, .note, .sub, .why, .detail, .help, small, .explain, .lede, .intro, .caption";
        const BADGE =
          ".chip, .badge, .tag, .status, .state, .set-chip, .count, .mark";
        const HEADING = "h1, h2, h3, h4, h5, h6";
        const words = (s: string): number =>
          s.split(/\s+/).filter((w) => /[\p{L}\p{N}]/u.test(w)).length;
        const mainEl = document.querySelector("#main");
        const out = { words: 0, text: [] as string[] };
        const walker = document.createTreeWalker(
          document.body,
          NodeFilter.SHOW_TEXT,
        );
        for (let n = walker.nextNode(); n; n = walker.nextNode()) {
          const el = n.parentElement;
          const raw = n.textContent ?? "";
          if (!el || raw.trim() === "" || !mainEl?.contains(el)) continue;
          if (
            el.closest(
              "script, style, noscript, .visually-hidden, [aria-hidden=true]",
            )
          )
            continue;
          if (
            !el.checkVisibility({
              checkOpacity: true,
              checkVisibilityCSS: true,
            })
          )
            continue;
          const box = el.getBoundingClientRect();
          if (box.width === 0 || box.height === 0) continue;
          const w = words(raw);
          if (w === 0 || el.closest(BADGE) || el.closest(HEADING)) continue;
          if (el.closest(HELPER)) {
            out.words += w;
            out.text.push(raw.replace(/\s+/g, " ").trim());
          }
        }
        return out;
      },
    );
    if (WRITE) {
      mkdirSync(OUT, { recursive: true });
      const file = key.replace(/[^a-z0-9]+/gi, "_").replace(/^_|_$/g, "");
      writeFileSync(
        resolve(OUT, `${file}.json`),
        JSON.stringify({ page: key, scenario, ...helper }, null, 1),
      );
      return;
    }
    expect(verdict(key, helper.words, budgets), helper.text.join(" | ")).toBe(
      undefined,
    );
  });
}
