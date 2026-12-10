// SPDX-License-Identifier: AGPL-3.0-or-later
// The full-page "New workspace" route, scanned by axe empty and opened from a repository, on the
// fixture backend (the dialog on /workspaces is the same form).
import { expect, test } from "./fixture";
import { expectNoAxeViolations } from "./support";

test.describe("new workspace page", () => {
  test("has no axe violations, empty and with a repository filled in", async ({
    page,
    backend,
  }) => {
    await backend.control.reset("git-identities");
    await backend.signIn(page);

    await page.goto("/workspaces/new");
    await expect(
      page.getByRole("region", { name: "New workspace" }),
    ).toBeVisible();
    await expectNoAxeViolations(page, "empty form");

    await page.goto(
      `/workspaces/new?url=${encodeURIComponent("https://github.com/acme/fresh.git")}`,
    );
    await expect(page.getByLabel("Git repository (HTTPS)")).toHaveValue(
      "https://github.com/acme/fresh.git",
    );
    await expectNoAxeViolations(page, "form opened from a repository");
  });
});

test.describe("scratch workspace", () => {
  test("the Scratch button makes scratch-N with no repository and opens it", async ({
    page,
    request,
    backend,
  }) => {
    await backend.control.reset("lived-in");
    await backend.signIn(page);
    await page.goto("/workspaces");
    await page.getByRole("button", { name: "Scratch", exact: true }).click();
    await expect(page).toHaveURL(/\/workspaces\/scratch-\d+/);
    const name = decodeURIComponent(
      new URL(page.url()).pathname.split("/")[2]!,
    );
    const response = await request.get(`/api/workspaces/${name}`, {
      headers: { Authorization: `Bearer ${backend.token}` },
    });
    const made = (await response.json()) as { repositories: unknown[] };
    expect(made.repositories).toEqual([]);
  });

  test("the form opened empty creates with zero repository rows", async ({
    page,
    request,
    backend,
  }) => {
    await backend.control.reset("lived-in");
    await backend.signIn(page);
    await page.goto("/workspaces/new?empty=1");
    await expect(page.getByTestId("repo-row")).toHaveCount(0);
    await expect(page.getByLabel("Name")).toHaveValue(/^scratch-\d+$/);
    const name = await page.getByLabel("Name").inputValue();
    await page.getByRole("button", { name: "Create workspace" }).click();
    await expect(page).toHaveURL(/\/workspaces$/);
    const response = await request.get(`/api/workspaces/${name}`, {
      headers: { Authorization: `Bearer ${backend.token}` },
    });
    expect(response.ok()).toBe(true);
    const body = (await response.json()) as { repositories: unknown[] };
    expect(body.repositories).toEqual([]);
  });
});
