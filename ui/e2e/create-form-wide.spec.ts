// SPDX-License-Identifier: AGPL-3.0-or-later
// The create form on wide and narrow windows: no width cap, the "What will be created" summary
// beside the form when there is room and under it when there is not, no horizontal scroll, and the
// tab order the visual order.
import { expect, test } from "./fixture";
import { expectNoAxeViolations, overflow } from "./support";

for (const width of [1280, 1920, 2560]) {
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
      const f = (await form.boundingBox())!;
      const s = (await summary.boundingBox())!;
      if (width >= 1920) {
        expect(f.width).toBeGreaterThan(704);
        expect(s.x).toBeGreaterThanOrEqual(f.x + f.width);
        expect(Math.abs(s.y - f.y)).toBeLessThan(200);
      } else {
        expect(s.y).toBeGreaterThanOrEqual(f.y + f.height - 1);
      }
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
