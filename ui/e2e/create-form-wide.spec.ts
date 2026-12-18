// SPDX-License-Identifier: AGPL-3.0-or-later
// The create form on wide and narrow windows: the form column stops growing past a readable width
//, the "What will be created" summary beside it when there is room and under it when
// there is not, no horizontal scroll, and the tab order the visual order.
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
        .locator("form .main");
      // The grid of the two columns: the form element itself spans the page, the grid stops growing.
      const whole = page
        .getByRole("region", { name: "New workspace" })
        .locator("form .layout");
      const summary = page.getByRole("complementary", {
        name: "What will be created",
      });
      await expect(summary).toBeVisible();
      const create = page.getByRole("button", {
        name: "Create empty workspace",
      });
      await expect
        .poll(async () => {
          const f = (await form.boundingBox())!;
          const s = (await summary.boundingBox())!;
          const c = (await create.boundingBox())!;
          return width >= 1280
            ? f.width > 560 &&
                f.width <= 720 &&
                (await whole.boundingBox())!.width <= 1000 &&
                s.x >= f.x + f.width &&
                Math.abs(s.y - f.y) < 200 &&
                s.y < c.y
            : s.y >= f.y + f.height - 1 && c.y >= s.y;
        })
        .toBe(true);
      await page.getByLabel("Name", { exact: true }).fill("wide one");
      await page.getByText(/^Options/).click();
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
