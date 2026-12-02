// SPDX-License-Identifier: AGPL-3.0-or-later
// The dialogs and menus of the workspace screens under the wrapping check: no word breaks in the
// middle and no button wraps while the row menu, the create form, the rename dialog or the delete
// dialog is open, at phone width and at the largest text size. `wrapping.spec.ts` sees pages at
// rest only, and a dialog is a layer the page check never opens.
import type { Page } from "@playwright/test";
import { expect, test } from "./fixture";
import { staysEmpty, wraps } from "./support";
import { card, installReset, openDetail, openList } from "./workspaces-support";

installReset();

const SIZES = [
  { name: "390 px wide", width: 390, fontSize: "100%" },
  {
    name: "390 px wide at the largest text size",
    width: 390,
    fontSize: "200%",
  },
  {
    name: "1280 px wide at the largest text size",
    width: 1280,
    fontSize: "200%",
  },
] as const;

/** The layer on top of the page: a dialog (or alert dialog), the create form or an open menu. */
const LAYER =
  "[role=dialog],[role=alertdialog],[role=menu],[aria-labelledby=new-ws-title]";

const enlarge = (page: Page, fontSize: string) =>
  page.evaluate((value) => {
    document.documentElement.style.fontSize = value;
  }, fontSize);

for (const size of SIZES) {
  test.describe(`at ${size.name}`, () => {
    test.use({ viewport: { width: size.width, height: 900 } });

    test("the row menu wraps nothing", async ({ page, backend }) => {
      await openList(page, backend);
      await enlarge(page, size.fontSize);
      await card(page, "web-shop")
        .getByRole("button", { name: "More about web-shop" })
        .click();
      await expect(page.getByRole("menuitem").first()).toBeVisible();
      await staysEmpty(page, () => wraps(page, LAYER));
    });

    test("the create form wraps nothing", async ({ page, backend }) => {
      await openList(page, backend);
      await enlarge(page, size.fontSize);
      await page.getByRole("button", { name: "New workspace" }).first().click();
      await expect(
        page.getByRole("region", { name: "New workspace" }),
      ).toBeVisible();
      await staysEmpty(page, () => wraps(page, LAYER));
    });

    test("the rename dialog wraps nothing", async ({ page, backend }) => {
      await openDetail(page, backend, "web-shop");
      await enlarge(page, size.fontSize);
      await page.getByRole("button", { name: /^Rename / }).click();
      await expect(
        page.getByRole("dialog", { name: "Rename workspace" }),
      ).toBeVisible();
      await staysEmpty(page, () => wraps(page, LAYER));
    });

    test("the delete dialog, with unsaved work listed, wraps nothing", async ({
      page,
      backend,
    }) => {
      await openDetail(page, backend, "docs-site", "settings");
      await enlarge(page, size.fontSize);
      await page.getByRole("button", { name: "Delete workspace…" }).click();
      await expect(
        page.getByRole("alertdialog", { name: "Delete docs-site?" }),
      ).toContainText("M content/intro.md");
      await staysEmpty(page, () => wraps(page, LAYER));
    });
  });
}
