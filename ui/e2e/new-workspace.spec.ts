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

test.describe("new workspace like an existing one", () => {
  test("the list row menu opens the form filled in, and the copy has the same repositories and settings", async ({
    page,
    request,
    backend,
  }) => {
    await backend.control.reset("lived-in");
    await backend.signIn(page);
    await page.goto("/workspaces");
    await page.getByRole("button", { name: "More about docs-site" }).click();
    await page
      .getByRole("menuitem", { name: "New workspace like this" })
      .click();
    await expect(page).toHaveURL(/\/workspaces\/new\?like=/);
    await expect(page.getByLabel("Name")).toHaveValue("docs-site 2");
    await expect(page.getByLabel("Git repository (HTTPS)")).toHaveValue(
      "https://github.com/acme/docs-site.git",
    );
    await expect(page.getByLabel("Memory (GiB)")).toHaveValue("4");
    await page.getByRole("button", { name: "Create workspace" }).click();
    await expect(page).toHaveURL(/\/workspaces\/(?!new)[^/]+$/);
    const id = new URL(page.url()).pathname.split("/")[2]!;
    const response = await request.get(`/api/workspaces/${id}`, {
      headers: { Authorization: `Bearer ${backend.token}` },
    });
    const made = (await response.json()) as {
      name: string;
      memory_mib: number;
      repositories: { url: string; directory: string }[];
    };
    expect(made.name).toBe("docs-site 2");
    expect(made.memory_mib).toBe(4096);
    expect(made.repositories.map((r) => [r.url, r.directory])).toEqual([
      ["https://github.com/acme/docs-site.git", "docs-site"],
    ]);
  });

  test("the workspace page links to the same filled form, which has no axe violations", async ({
    page,
    backend,
  }) => {
    await backend.control.reset("lived-in");
    await backend.signIn(page);
    await page.goto("/workspaces");
    await page
      .getByRole("link", { name: /docs-site/ })
      .first()
      .click();
    await page.getByRole("link", { name: "New workspace like this" }).click();
    await expect(page).toHaveURL(/\/workspaces\/new\?like=/);
    await expect(page.getByLabel("Name", { exact: true })).toHaveValue(
      "docs-site 2",
    );
    await expectNoAxeViolations(page, "form opened like a workspace");
  });
});
