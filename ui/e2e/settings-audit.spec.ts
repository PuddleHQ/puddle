// SPDX-License-Identifier: AGPL-3.0-or-later
// A saved settings change on the Settings screen shows on Activity: the setting, its new value and
// its old one, with who made it. Against the real API on the fixture backend.
import { expect, test } from "./fixture";

test.beforeEach(async ({ backend }) => {
  await backend.control.reset("lived-in");
});

test("turning on private networks shows on Activity with both values", async ({
  page,
  backend,
}) => {
  await backend.installClock(page);
  await backend.signIn(page);
  await page.goto("/settings/network");
  await page.getByLabel("Private networks").check();
  await expect(page.getByText("Saved.").first()).toBeVisible();

  await page.goto("/activity");
  const changes = page
    .locator("tbody tr.row")
    .filter({ hasText: "Settings changed" });
  await expect(changes).toHaveCount(1);
  await expect(changes.first()).toContainText(
    "Settings changed: All workspaces, Private networks on (was default), by api",
  );
  await expect(changes.first()).toContainText("Succeeded");
});

test("turning it off again adds a second entry with the values the other way round", async ({
  page,
  backend,
}) => {
  await backend.installClock(page);
  await backend.signIn(page);
  await page.goto("/settings/network");
  const toggle = page.getByLabel("Private networks");
  await toggle.check();
  await expect(page.getByText("Saved.").first()).toBeVisible();
  await toggle.uncheck();
  await expect(page.getByText("Saved.").first()).toBeVisible();

  await page.goto("/activity");
  const changes = page
    .locator("tbody tr.row")
    .filter({ hasText: "Settings changed" });
  await expect(changes).toHaveCount(2);
  await expect(changes.first()).toContainText(
    "Private networks off (was on), by api",
  );
  await expect(changes.nth(1)).toContainText(
    "Private networks on (was default), by api",
  );
});
