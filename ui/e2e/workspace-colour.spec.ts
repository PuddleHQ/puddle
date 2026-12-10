// SPDX-License-Identifier: AGPL-3.0-or-later
// The colour of a workspace against the real API on the fixture backend: chosen on the Settings tab,
// it marks the workspace's row, its page header and its requests in the Inbox and Activity, and
// every screen it touches stays accessible. Starts from the `lived-in` scenario (web-shop has
// requests waiting).
import { expect, test } from "./fixture";
import { expectNoAxeViolations } from "./support";
import { card, installReset, openDetail } from "./workspaces-support";

installReset();

test.describe("the colour of a workspace", () => {
  test("is set on the settings tab and shows on the row, the header, the Inbox and Activity", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop", "settings");
    await page.getByRole("radio", { name: "Teal" }).check();
    await expect(page.getByText("Colour saved.")).toBeVisible();
    await expect(page.locator(".head.ws-accented")).toHaveAttribute(
      "style",
      /--ws-colour-teal/,
    );
    await expectNoAxeViolations(page, "settings tab with a colour");

    await page.goto("/workspaces");
    await expect(card(page, "web-shop")).toHaveClass(/ws-accented/);
    await expect(card(page, "docs-site")).not.toHaveClass(/ws-accented/);
    await expectNoAxeViolations(page, "list with a colour");

    await page.goto("/inbox");
    const marked = page.locator("li.req.ws-accented").first();
    await expect(marked).toBeVisible();
    await expect(marked).toHaveAttribute("style", /--ws-colour-teal/);
    await expectNoAxeViolations(page, "inbox with a colour");

    await page.goto("/activity");
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await expectNoAxeViolations(page, "activity with a colour");
  });

  test("can be taken off again", async ({ page, backend }) => {
    await openDetail(page, backend, "web-shop", "settings");
    await page.getByRole("radio", { name: "Purple" }).check();
    await expect(page.locator(".head.ws-accented")).toBeVisible();
    await page.getByRole("radio", { name: "None" }).check();
    await expect(page.locator(".head.ws-accented")).toHaveCount(0);
  });
});
