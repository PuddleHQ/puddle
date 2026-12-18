// SPDX-License-Identifier: AGPL-3.0-or-later
// "Sign in to the proxy <host> with your Windows account?" against the real API on the fixture
// backend: the question in the inbox and the badge, Allow and Deny, and the answer in Settings,
// where Remove takes it back. The fixture's `proxy_sign_in_ask` step puts the question as the
// host's proxy chain does when a proxy the network announced asks for a sign-in.
import type { Backend } from "./fixture";
import { expect, test } from "./fixture";
import { expectNoAxeViolations } from "./support";

async function ask(backend: Backend, host: string): Promise<void> {
  await backend.control.step({ do: "proxy_sign_in_ask", host });
}

const question = (page: import("@playwright/test").Page, host: string) =>
  page
    .getByRole("region", { name: "Proxy sign-in" })
    .locator(`li[data-proxy-host=${JSON.stringify(host)}]`);

test.beforeEach(async ({ backend }) => {
  await backend.control.reset("lived-in");
});

test("a waiting proxy is asked about in the inbox and counts in the badge, and Allow keeps the answer in Settings until it is removed", async ({
  page,
  backend,
}) => {
  await ask(backend, "wpad-proxy.test");
  await backend.signIn(page);
  await page.goto("/inbox");
  const item = question(page, "wpad-proxy.test");
  await expect(item).toContainText(
    "Sign in to the proxy wpad-proxy.test with your Windows account?",
  );
  const waiting = (await backend.control.state()).pending + 1;
  await expect(page.getByTestId("pending-badge")).toHaveText(
    new RegExp(String(waiting)),
  );
  await expectNoAxeViolations(page, "inbox with a proxy sign-in question");

  await item
    .getByRole("button", { name: "Allow signing in to wpad-proxy.test" })
    .click();
  await expect(item).toHaveCount(0);

  await page.goto("/settings/network");
  const answers = page.getByRole("list", { name: "Windows sign-in answers" });
  await expect(answers).toContainText("wpad-proxy.test");
  await expect(answers).toContainText("Allowed");
  await expectNoAxeViolations(page, "network settings with a sign-in answer");
  await answers
    .getByRole("button", { name: "Remove the answer for wpad-proxy.test" })
    .click();
  await expect(answers).toHaveCount(0);
});

test("a question that comes while the inbox is open appears without a reload, and Deny is kept as denied", async ({
  page,
  backend,
}) => {
  await backend.signIn(page);
  await page.goto("/inbox");
  await expect(
    page.getByRole("heading", { level: 1, name: "Inbox" }),
  ).toBeVisible();
  await ask(backend, "late-proxy.test");
  const item = question(page, "late-proxy.test");
  await item
    .getByRole("button", { name: "Deny signing in to late-proxy.test" })
    .click();
  await expect(item).toHaveCount(0);
  await page.goto("/settings/network");
  const answers = page.getByRole("list", { name: "Windows sign-in answers" });
  await expect(answers).toContainText("late-proxy.test");
  await expect(answers).toContainText("Denied");
});
