// SPDX-License-Identifier: AGPL-3.0-or-later
// The layout audit (docs/ui-layout.md): every page and the main dialogs at each of `WIDTHS`, as
// screenshots and box sizes for a person to read. It asserts nothing, so it is not a gate and runs
// only when asked:
//   PUDDLE_LAYOUT_SHOTS=/some/folder PUDDLE_E2E_PROJECTS=chromium npx playwright test e2e/layout-shots.spec.ts
// The folder gets `<page>-<width>.jpg`, the same with `-long` for the run where every host, URL and
// path is 120 characters longer, and `<page>.json` with the box sizes per width.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "./fixture";
import {
  contentShown,
  lengthenUserStrings,
  PAGES,
  scenarioFor,
} from "./support";
import { atEachWidth } from "./widths";

const dir = process.env["PUDDLE_LAYOUT_SHOTS"] ?? "";
const slug = (path: string) =>
  path.replace(/^\//, "").replace(/\//g, "_") || "root";

/** A dialog, the page it opens from and the button that opens it. */
const DIALOGS = [
  ["/workspaces", "About Puddle", "About Puddle"],
  ["/inbox", "Keyboard shortcuts", "Keyboard shortcuts"],
  ["/rules", "Add rule", "Add a rule"],
  ["/identities", "Add identity", "Add identity"],
  ["/workspaces/web-shop", "Connect to web-shop", "Connect to web-shop"],
  ["/workspaces/web-shop", "Rename", "Rename workspace"],
  [
    "/workspaces/web-shop/settings/environment",
    "Add variable or secret",
    "Add a variable",
  ],
] as const;

test.describe("layout shots", () => {
  test.skip(dir === "", "set PUDDLE_LAYOUT_SHOTS to a folder to run the audit");
  test.setTimeout(120_000);

  for (const entry of Object.values(PAGES)) {
    for (const long of [false, true]) {
      test(`${entry.path}${long ? " with long values" : ""}`, async ({
        page,
        backend,
      }) => {
        await backend.control.reset(scenarioFor(entry.path));
        if (long) await lengthenUserStrings(page);
        await backend.installClock(page);
        await backend.signIn(page);
        await page.goto(entry.path);
        await expect(page.locator("h1").first()).toBeVisible();
        // A page that no gate drives may never show its content; the shot of what it shows is
        // still the audit's answer.
        await contentShown(page, entry.path).catch(() => undefined);
        const name = `${slug(entry.path)}${long ? "-long" : ""}`;
        const read = await atEachWidth(page, dir, name);
        writeFileSync(join(dir, `${name}.json`), JSON.stringify(read, null, 1));
      });
    }
  }

  for (const [path, button, title] of DIALOGS) {
    test(`the ${title} dialog`, async ({ page, backend }) => {
      await backend.control.reset(scenarioFor(path));
      await backend.installClock(page);
      await backend.signIn(page);
      await page.goto(path);
      await page.getByRole("button", { name: button }).first().click();
      const dialog = page.getByRole("dialog").first();
      await expect(dialog).toBeVisible();
      const name = `dialog_${title.toLowerCase().replace(/[^a-z]+/g, "-")}`;
      const sizes: Record<number, number> = {};
      await atEachWidth(page, dir, name, async () => {
        sizes[page.viewportSize()!.width] = Math.round(
          (await dialog.boundingBox())!.width,
        );
      });
      writeFileSync(join(dir, `${name}.json`), JSON.stringify(sizes));
    });
  }
});
