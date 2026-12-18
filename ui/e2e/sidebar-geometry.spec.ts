// SPDX-License-Identifier: AGPL-3.0-or-later
// A sidebar keeps everything it draws inside its own column: the search box, every link and its
// hover or current-page fill. A grid track that grows to its widest child (an input's default
// width, a long label) pushes these over the page beside it without widening the page, so
// `overflow` and the 200 % zoom test do not see it. The widths are a 1280 px window at 100, 125,
// 150 and 200 % zoom (CSS px), and the 800 px window the narrow layout starts just below.
import type { Page } from "@playwright/test";
import { type Backend, expect, test } from "./fixture";
import { spillsPast, staysEmpty } from "./support";
import { installReset, openDetail } from "./workspaces-support";

installReset();

const WIDTHS = [1280, 1024, 853, 800, 640];

async function expectColumnHoldsItsContent(
  page: Page,
  column: ReturnType<Page["locator"]>,
) {
  const links = column.getByRole("link");
  await expect(links.first()).toBeVisible();
  await staysEmpty(page, () => spillsPast(column), "idle");
  await links.nth(Math.min(1, (await links.count()) - 1)).hover();
  await staysEmpty(page, () => spillsPast(column), "hovered");
}

async function openGlobalSettings(page: Page, backend: Backend) {
  await backend.installClock(page);
  await backend.signIn(page);
  await page.goto("/settings");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
}

for (const width of WIDTHS) {
  test.describe(`at ${width} px wide`, () => {
    test.use({ viewport: { width, height: 800 } });

    test("the workspace settings sidebar holds its search box and links", async ({
      page,
      backend,
    }) => {
      await openDetail(page, backend, "web-shop", "settings");
      const column = page.locator(".side");
      await expectColumnHoldsItsContent(page, column);
      await expect(
        column.getByRole("link", { name: "General" }),
      ).toHaveAttribute("aria-current", "page");
      await column.getByRole("searchbox").fill("memory");
      await expectColumnHoldsItsContent(page, column);
    });

    test("the settings page sidebar holds its search box and links", async ({
      page,
      backend,
    }) => {
      await openGlobalSettings(page, backend);
      const column = page.locator(".side");
      await expectColumnHoldsItsContent(page, column);
      await column.getByRole("searchbox").fill("network");
      await expectColumnHoldsItsContent(page, column);
    });
  });
}
