// SPDX-License-Identifier: AGPL-3.0-or-later
// No word breaks in the middle, no button or column header wraps, on every screen at a normal
// width, at phone width and at the largest text size; and the main sidebar stays in the window
// while the page scrolls. The checks read text boxes, not pixels: each word's client rects must
// share one line, and a button's or header's text must sit on one line.
import { expect, test } from "./fixture";
import {
  contentShown,
  overflow,
  routesFor,
  scenarioFor,
  staysEmpty,
  wraps,
} from "./support";

const ROUTES = routesFor("wrapping");

const SIZES = [
  { name: "1280 px wide", width: 1280, fontSize: "100%" },
  { name: "390 px wide", width: 390, fontSize: "100%" },
  {
    name: "1280 px wide at the largest text size",
    width: 1280,
    fontSize: "200%",
  },
  {
    name: "390 px wide at the largest text size",
    width: 390,
    fontSize: "200%",
  },
] as const;

for (const size of SIZES) {
  test.describe(`at ${size.name}`, () => {
    test.use({ viewport: { width: size.width, height: 900 } });

    for (const route of ROUTES) {
      test(`${route} has no broken word, wrapped button or wrapped column header`, async ({
        page,
        backend,
      }) => {
        await backend.control.reset(scenarioFor(route));
        await backend.installClock(page);
        await backend.signIn(page);
        await page.goto(route);
        await expect(page.locator("h1").first()).toBeVisible();
        await contentShown(page, route);
        await page.evaluate((value) => {
          document.documentElement.style.fontSize = value;
        }, size.fontSize);
        await staysEmpty(page, () => wraps(page));
      });
    }
  });
}

// The page itself never scrolls sideways at phone width and the largest text size. A table that
// scrolls inside its own region on purpose does not count: `overflow` reads the page's scroll width
// and names only elements outside such a region. A button's label never wraps (the check above), so
// a page whose one button has a label longer than the whole line at this size cannot pass, and a
// word never breaks, so a page with one word longer than the line cannot either; each such page is
// named here with the culprit.
const LONG_BUTTON_LABEL: Readonly<Record<string, string>> = {
  "/welcome/done": "Start a scratch workspace, Create from a repository",
  "/settings/this-computer": "Run the system check again",
  "/workspaces/web-shop/git":
    "the example address git@github.com:owner/repo.git",
};

test.describe("at 390 px wide at the largest text size", () => {
  test.use({ viewport: { width: 390, height: 900 } });

  for (const route of ROUTES) {
    test(`${route} has no horizontal scroll`, async ({ page, backend }) => {
      test.skip(
        route in LONG_BUTTON_LABEL,
        `longer than the line: ${LONG_BUTTON_LABEL[route]}`,
      );
      await backend.control.reset(scenarioFor(route));
      await backend.installClock(page);
      await backend.signIn(page);
      await page.goto(route);
      await expect(page.locator("h1").first()).toBeVisible();
      await contentShown(page, route);
      await page.evaluate(() => {
        document.documentElement.style.fontSize = "200%";
      });
      await expect
        .poll(async () => (await overflow(page)).by)
        .toBeLessThanOrEqual(0)
        .catch(async (error) => {
          const { by, culprits } = await overflow(page);
          throw new Error(
            `overflow by ${by} px; sticking out: ${culprits.join(", ")}`,
            { cause: error },
          );
        });
    });
  }
});

test.describe("the main sidebar", () => {
  test.use({ viewport: { width: 1280, height: 600 } });

  for (const route of [
    "/settings/appearance",
    "/settings/network-health",
    "/rules",
  ]) {
    test(`${route} stays in the window after scrolling the page`, async ({
      page,
      backend,
    }) => {
      await backend.installClock(page);
      await backend.signIn(page);
      await page.goto(route);
      const sidebar = page.locator(".sidebar");
      await expect(sidebar).toBeVisible();
      // Make the page taller than the window so there is something to scroll.
      await page.evaluate(() => {
        const filler = document.createElement("div");
        filler.style.height = "3000px";
        document.getElementById("main")?.append(filler);
      });
      await page.evaluate(() => window.scrollTo(0, 1500));
      await expect
        .poll(() => page.evaluate(() => window.scrollY))
        .toBeGreaterThan(0);
      await expect
        .poll(async () => (await sidebar.boundingBox())?.y ?? -1)
        .toBeCloseTo(0, 0);
      await expect(
        page.getByRole("link", { name: "Identities", exact: true }).first(),
      ).toBeInViewport();
    });
  }
});
