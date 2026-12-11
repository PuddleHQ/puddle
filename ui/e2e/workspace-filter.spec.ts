// SPDX-License-Identifier: AGPL-3.0-or-later
// The workspace list with a dozen workspaces against the fixture backend: the filter box narrows by
// name or repository (the slash key focuses it), the sort menu orders the rows and is remembered,
// and an empty result says what was filtered and offers Clear.
import type { Page } from "@playwright/test";
import { expect, test } from "./fixture";
import { expectNoAxeViolations } from "./support";

const names = async (page: Page) =>
  (await page.locator("ul[aria-label='Workspaces'] h2").allTextContents()).map(
    (n) => n.trim(),
  );

test.describe("filtering and sorting the workspace list", () => {
  test.beforeEach(async ({ page, backend }) => {
    await backend.control.reset("twelve-workspaces");
    await backend.signIn(page);
    await page.goto("/workspaces");
    await expect(page.locator("ul[aria-label='Workspaces'] h2")).toHaveCount(
      12,
    );
  });

  test("filters by name and by repository, and Clear brings every row back", async ({
    page,
  }) => {
    await page.keyboard.press("/");
    const box = page.getByRole("searchbox", { name: "Filter workspaces" });
    await expect(box).toBeFocused();

    await box.fill("orchard");
    await expect
      .poll(() => names(page))
      .toEqual(["birch", "dogwood", "fir", "hazel", "juniper", "larch"]);

    await box.fill("ELM");
    await expect.poll(() => names(page)).toEqual(["elm"]);

    await box.fill("nothing-like-this");
    await expect(page.getByText(/No workspace matches/)).toContainText(
      "nothing-like-this",
    );
    await expectNoAxeViolations(page, "list with an empty filter result");
    await page.getByRole("button", { name: "Clear filter" }).click();
    await expect(box).toHaveValue("");
    await expect(page.locator("ul[aria-label='Workspaces'] h2")).toHaveCount(
      12,
    );
  });

  test("sorts running first and newest first, and keeps the order over a reload", async ({
    page,
  }) => {
    const sort = page.getByRole("combobox", { name: "Sort" });
    await expect.poll(async () => (await names(page))[0]).toBe("alder");

    await sort.selectOption("status");
    await expect
      .poll(async () => (await names(page)).slice(0, 4))
      .toEqual(["dogwood", "hazel", "kauri", "alder"]);

    await sort.selectOption("created");
    await expect
      .poll(async () => (await names(page)).slice(0, 3))
      .toEqual(["alder", "fir", "kauri"]);

    await page.reload();
    await expect(sort).toHaveValue("created");
    await expect.poll(async () => (await names(page))[0]).toBe("alder");
    await expectNoAxeViolations(page, "list sorted by created");
  });
});
