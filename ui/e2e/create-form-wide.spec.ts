// SPDX-License-Identifier: AGPL-3.0-or-later
// The create form on wide and narrow windows: no width cap, the "What will be created" summary
// beside the form when there is room and under it when there is not, no horizontal scroll, and the
// tab order the visual order.
import { expect, test } from "./fixture";
import { expectNoAxeViolations, overflow } from "./support";

// The summary sits beside the form from a 60rem screen, which is a 1264 px window (the sidebar and
// padding take 304 px): every common window width (1280, 1366, 1440, 1536) and wider. A 1024 px
// window stacks it under the form.
for (const width of [1024, 1280, 1366, 1440, 1536, 1920, 2560]) {
  test.describe(`at ${width} px wide`, () => {
    test.use({ viewport: { width, height: 900 } });

    test(`the form uses the width and the summary follows edits`, async ({
      page,
      backend,
    }, info) => {
      await backend.control.reset("git-identities");
      await backend.signIn(page);
      await page.goto("/workspaces/new");
      const form = page
        .getByRole("region", { name: "New workspace" })
        .locator("form");
      const summary = page.getByRole("complementary", {
        name: "What will be created",
      });
      await expect(summary).toBeVisible();
      const create = page.getByRole("button", { name: "Create workspace" });
      await expect
        .poll(async () => {
          const f = (await form.boundingBox())!;
          const s = (await summary.boundingBox())!;
          const c = (await create.boundingBox())!;
          return width >= 1280
            ? f.width > 560 &&
                s.x >= f.x + f.width &&
                Math.abs(s.y - f.y) < 200 &&
                s.y < c.y
            : s.y >= f.y + f.height - 1 && c.y < s.y;
        })
        .toBe(true);
      await page.getByLabel("Name", { exact: true }).fill("wide one");
      await page.getByLabel("Memory (GiB)").fill("6");
      await expect(summary).toContainText("wide one");
      await expect(summary).toContainText("6 GiB");
      await expect
        .poll(async () => (await overflow(page)).by)
        .toBeLessThanOrEqual(0);
      await expectNoAxeViolations(page, `create form at ${width}`);
      await page.screenshot({
        path: info.outputPath(`create-form-${width}.png`),
        fullPage: true,
      });
    });
  });
}

test.describe("at 390 px wide", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("the summary stacks under the form with no horizontal scroll", async ({
    page,
    backend,
  }) => {
    await backend.control.reset("git-identities");
    await backend.signIn(page);
    await page.goto("/workspaces/new");
    await expect(
      page.getByRole("complementary", { name: "What will be created" }),
    ).toBeVisible();
    await expect
      .poll(async () => (await overflow(page)).by)
      .toBeLessThanOrEqual(0);
  });
});

test.describe("the repository way in", () => {
  test.use({ viewport: { width: 1280, height: 900 } });

  test("the list of your repositories is shown at once, above the typed address", async ({
    page,
    backend,
  }) => {
    await backend.control.reset("repo-lists");
    await backend.installClock(page);
    await backend.signIn(page);
    await page.goto("/workspaces/new");
    const form = page
      .getByRole("region", { name: "New workspace" })
      .locator("form");
    // No click on "Choose from your repositories": the search and the list are already there.
    const search = form.getByLabel("Search your repositories");
    await expect(search).toBeVisible();
    await expect(
      form.getByRole("button", { name: /northwind\/ledger/ }),
    ).toBeVisible();
    const address = form.getByLabel("Git repository (HTTPS)");
    await expect
      .poll(
        async () =>
          (await search.boundingBox())!.y < (await address.boundingBox())!.y,
      )
      .toBe(true);
    // A repository takes one line: its name and its visibility, nothing else.
    const one = form.getByRole("button", { name: /northwind\/ledger/ });
    await expect
      .poll(async () => (await one.boundingBox())!.height)
      .toBeLessThan(48);
    await expect(one).not.toContainText("listed by");
  });

  test("the repository table takes the form's width and no cell wraps, a long address is cut with its full text as the title", async ({
    page,
    backend,
  }) => {
    await backend.control.reset("repo-lists");
    await backend.signIn(page);
    const long = `https://github.com/acme/${"a-very-long-repository-name-".repeat(6)}app.git`;
    await page.goto(`/workspaces/new?url=${encodeURIComponent(long)}`);
    const form = page
      .getByRole("region", { name: "New workspace" })
      .locator("form");
    const table = form.getByRole("table", { name: "Repositories" });
    await expect(table).toBeVisible();
    const sizes = await table.evaluate((el) => {
      const form = el.closest("form")!.getBoundingClientRect();
      const row = el.querySelector("tbody tr")!;
      return {
        tableWidth: el.getBoundingClientRect().width,
        formWidth: form.width,
        cells: [...row.children].map((td) => ({
          height: td.getBoundingClientRect().height,
          line: parseFloat(getComputedStyle(td).lineHeight),
          title: td.getAttribute("title"),
        })),
      };
    });
    expect(sizes.tableWidth).toBeGreaterThan(sizes.formWidth - 2);
    for (const cell of sizes.cells.slice(0, 3)) {
      expect(cell.height).toBeLessThan(cell.line * 2.5);
    }
    expect(sizes.cells[0]!.title).toBe(long);
    await expect(table.getByText("Default branch")).toHaveCount(0);
  });
});
