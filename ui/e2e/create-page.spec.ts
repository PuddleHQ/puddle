// SPDX-License-Identifier: AGPL-3.0-or-later
// The create page as one page on the fixture backend, scenario `repo-lists`: the
// repository list is the first thing on it, one repository with the defaults costs two clicks, six
// lines of the list show at 1280x800, and a 2560 px window does not stretch the form.
import { expect, test } from "./fixture";
import { expectNoAxeViolations, overflow } from "./support";

test.describe("the create page at 1280x800", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("one repository with the defaults takes two clicks: check it, press Create", async ({
    page,
    backend,
  }) => {
    await backend.control.reset("repo-lists");
    await backend.installClock(page);
    await backend.signIn(page);
    await page.goto("/workspaces/new");
    const line = page.getByRole("checkbox", { name: /northwind\/ledger/ });
    await expect(line).toBeVisible();
    await line.click();
    await expect(page.getByTestId("repo-row")).toHaveCount(1);
    await page.getByRole("button", { name: "Create workspace" }).click();
    await expect(page).toHaveURL(/\/workspaces$/);
    await expect(
      page.getByRole("article", { name: "ledger", exact: true }),
    ).toBeVisible();
  });

  test("the search field has the focus, the list is one line per repository, six lines show without scrolling the page, and Create is on screen", async ({
    page,
    backend,
  }) => {
    await backend.control.reset("repo-lists");
    await backend.installClock(page);
    await backend.signIn(page);
    await page.goto("/workspaces/new");
    const search = page.getByLabel("Search or paste a URL");
    await expect(search).toBeFocused();
    const list = page.getByRole("list", { name: "Your repositories" });
    await expect(list.getByRole("listitem").first()).toBeVisible();
    const lines = await list.getByRole("listitem").evaluateAll((items) =>
      items.slice(0, 6).map((li) => {
        const box = li.getBoundingClientRect();
        return { height: box.height, bottom: box.bottom };
      }),
    );
    expect(lines.length).toBeGreaterThanOrEqual(6);
    for (const one of lines) expect(one.height).toBeLessThan(48);
    const create = await page
      .getByRole("button", { name: "Create empty workspace" })
      .boundingBox();
    expect(create!.y + create!.height).toBeLessThanOrEqual(800);
    expect(Math.max(...lines.map((l) => l.bottom))).toBeLessThanOrEqual(800);
    await expect
      .poll(async () => (await overflow(page)).by)
      .toBeLessThanOrEqual(0);
    await expectNoAxeViolations(page, "create page, list shown");
  });

  test("a chosen row is edited in place: directory, identity and push sit next to the repository", async ({
    page,
    backend,
  }) => {
    await backend.control.reset("repo-lists");
    await backend.installClock(page);
    await backend.signIn(page);
    await page.goto("/workspaces/new");
    await page.getByRole("checkbox", { name: /northwind\/ledger/ }).click();
    const row = page.getByTestId("repo-row");
    await expect(row.getByLabel(/^Directory of /)).toBeVisible();
    await expect(row.getByLabel(/^Git identity of /)).toBeVisible();
    await expect(row.getByLabel(/^Push to /)).toBeChecked();
    await expect(page.getByText(/^Options/)).toBeVisible();
    await expect(page.getByLabel("Memory (GiB)")).toBeHidden();
    await expectNoAxeViolations(page, "create page, one row chosen");
  });
});

test.describe("the create page on a wide monitor", () => {
  test.use({ viewport: { width: 2560, height: 1200 } });

  test("the form column and the summary keep their width instead of following the monitor", async ({
    page,
    backend,
  }) => {
    await backend.control.reset("repo-lists");
    await backend.installClock(page);
    await backend.signIn(page);
    await page.goto("/workspaces/new");
    await page.getByRole("checkbox", { name: /northwind\/ledger/ }).click();
    const whole = await page
      .getByRole("region", { name: "New workspace" })
      .locator("form .layout")
      .boundingBox();
    expect(whole!.width).toBeLessThanOrEqual(1000);
    const table = await page
      .getByRole("table", { name: "Repositories" })
      .boundingBox();
    expect(table!.width).toBeLessThanOrEqual(720);
    await expect
      .poll(async () => (await overflow(page)).by)
      .toBeLessThanOrEqual(0);
  });
});
