// SPDX-License-Identifier: AGPL-3.0-or-later
// "Allow all N" for an inbox group against the real API on the fixture backend: a burst of 20 hosts
// (an Azure Artifacts style restore) is answered with one click and one confirm, and the rule the
// service stores is the narrowest one that covers them.
import { type Backend, expect, test } from "./fixture";

interface Rule {
  effect: "allow" | "deny";
  pattern: string;
  pattern_kind: "exact" | "suffix";
  scope: { type: "global" } | { type: "workspace"; workspace: string };
}

async function openBurst(
  backend: Backend,
  page: import("@playwright/test").Page,
  hosts: string[],
) {
  for (const host of hosts) {
    await backend.control.step({ do: "request", workspace: "shop", host });
  }
  await backend.signIn(page);
  await page.goto("/inbox");
  await expect(
    page.getByRole("heading", { level: 1, name: "Inbox" }),
  ).toBeVisible();
}

const storedRules = async (
  request: import("@playwright/test").APIRequestContext,
  backend: Backend,
) =>
  (
    (await (
      await request.get("/api/rules", {
        headers: { Authorization: `Bearer ${backend.token}` },
      })
    ).json()) as { rules: Rule[] }
  ).rules;

test("20 shard hosts are allowed with one click, one confirm and one suffix rule", async ({
  page,
  request,
  backend,
}) => {
  const hosts = Array.from(
    { length: 20 },
    (_, i) => `${i + 1}vsblobprodcus${i + 1}.vsblob.vsassets.io`,
  );
  await openBurst(backend, page, hosts);
  await expect(page.locator("li.req", { hasText: ".vsblob." })).toHaveCount(20);

  await page
    .getByRole("button", { name: "Allow all 20 requests for vsassets.io" })
    .click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toContainText("*.vsblob.vsassets.io (20 waiting)");
  await dialog.getByRole("button", { name: "Allow all" }).click();

  await expect(page.locator("li.req", { hasText: ".vsblob." })).toHaveCount(0);
  const made = (await storedRules(request, backend)).filter((r) =>
    r.pattern.includes("vsblob"),
  );
  expect(made).toEqual([
    expect.objectContaining({
      effect: "allow",
      pattern: "*.vsblob.vsassets.io",
      pattern_kind: "suffix",
      scope: { type: "workspace", workspace: "shop" },
    }),
  ]);

  await page.getByRole("button", { name: "Undo all" }).click();
  await expect(page.locator("li.req", { hasText: ".vsblob." })).toHaveCount(20);
});

test("20 storage accounts of one provider are denied as 20 exact rules, never a suffix", async ({
  page,
  request,
  backend,
}) => {
  const hosts = Array.from(
    { length: 20 },
    (_, i) => `acct${i + 1}.blob.core.windows.net`,
  );
  await openBurst(backend, page, hosts);
  await page
    .getByRole("button", {
      name: "Deny all 20 requests for blob.core.windows.net",
    })
    .click();
  await page
    .getByRole("alertdialog")
    .getByRole("button", { name: "Deny all" })
    .click();
  await expect(page.locator("li.req", { hasText: ".blob.core." })).toHaveCount(
    0,
  );
  const made = (await storedRules(request, backend)).filter((r) =>
    r.pattern.endsWith(".blob.core.windows.net"),
  );
  expect(made).toHaveLength(20);
  expect(made.every((r) => r.pattern_kind === "exact")).toBe(true);
});

test("an Allow all that makes a suffix rule asks once to remove the rules it covers", async ({
  page,
  request,
  backend,
}) => {
  const hosts = ["a.cover.example.com", "b.cover.example.com"];
  await openBurst(backend, page, hosts);
  for (const pattern of ["old.cover.example.com", "older.cover.example.com"]) {
    const made = await request.post("/api/rules", {
      headers: { Authorization: `Bearer ${backend.token}` },
      data: {
        scope: { type: "workspace", workspace: "shop" },
        pattern,
        effect: "allow",
      },
    });
    expect(made.status()).toBe(201);
  }
  await page
    .getByRole("button", { name: "Allow all 2 requests for example.com" })
    .click();
  await page
    .getByRole("alertdialog")
    .getByRole("button", { name: "Allow all" })
    .click();
  const asked = page.getByRole("alertdialog", {
    name: "Also remove 2 rules that this rule covers?",
  });
  await expect(asked).toContainText("old.cover.example.com");
  await expect(asked).toContainText("older.cover.example.com");
  await asked.getByRole("button", { name: "Remove 2 rules" }).click();
  await expect(asked).toHaveCount(0);
  await expect
    .poll(async () =>
      (await storedRules(request, backend)).map((r) => r.pattern),
    )
    .toEqual(["*.cover.example.com"]);
});
