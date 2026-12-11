// SPDX-License-Identifier: AGPL-3.0-or-later
// The "Refused by design" list on a workspace's Network tab against the real API on the fixture
// backend, with UDP and IPv6 refusals planted in the audit log. Each test has a backend of its own.
import type { Page } from "@playwright/test";
import { type Backend, expect, test } from "./fixture";
import { expectNoAxeViolations, staysEmpty, watchCsp } from "./support";

async function open(page: Page, backend: Backend, workspace: string) {
  await backend.control.reset("refused-by-design");
  await backend.installClock(page);
  await backend.signIn(page);
  await page.goto(`/workspaces/${workspace}/network`);
  await expect(
    page.getByRole("heading", { name: "Rules that apply" }),
  ).toBeVisible();
}

test("lists this workspace's UDP and IPv6 destinations of the last hour, newest first, with a link per reason", async ({
  page,
  backend,
}) => {
  const csp = await watchCsp(page);
  await open(page, backend, "web-shop");
  const table = page.getByRole("table", {
    name: "Destinations refused by design",
  });
  await expect(table.getByRole("row")).toHaveCount(3);
  const udp = table.getByRole("row", { name: /192\.0\.2\.9:9999/ });
  await expect(udp.getByRole("cell")).toHaveText([
    "192.0.2.9:9999",
    "UDP. Puddle carries only TCP and DNS, so a tool that sends UDP (QUIC, WireGuard or NTP, for example) gets no answer.",
    "2",
    "2 minutes ago",
  ]);
  const v6 = table.getByRole("row", { name: /2001:db8::9/ });
  await expect(v6.getByRole("cell")).toHaveText([
    "[2001:db8::9]:443",
    "IPv6. Puddle does not carry IPv6, so a tool that connects to an IPv6 address gets a refusal.",
    "1",
    "5 minutes ago",
  ]);
  // Older than an hour, and another workspace's, are not listed.
  await expect(page.getByText("192.0.2.77")).toHaveCount(0);
  await expect(page.getByText("192.0.2.50")).toHaveCount(0);
  await expect(
    page.getByRole("link", { name: "UDP refusals in Activity" }),
  ).toHaveAttribute(
    "href",
    "/activity?workspace=web-shop&q=udp_unsupported&range=1h",
  );
  await expect(
    page.getByRole("link", { name: "IPv6 refusals in Activity" }),
  ).toHaveAttribute(
    "href",
    "/activity?workspace=web-shop&q=ipv6_unsupported&range=1h",
  );
  await expectNoAxeViolations(page);
  await staysEmpty(page, csp);
});

test("the Activity link opens the log on that workspace and reason", async ({
  page,
  backend,
}) => {
  await open(page, backend, "web-shop");
  await page.getByRole("link", { name: "IPv6 refusals in Activity" }).click();
  await expect(page).toHaveURL(
    /\/activity\?workspace=web-shop&q=ipv6_unsupported&range=1h$/,
  );
  await expect(page.getByText("2001:db8::9").first()).toBeVisible();
  await expect(page.getByText("192.0.2.9")).toHaveCount(0);
});

test("a workspace with only a UDP destination shows no IPv6 link, and the list is the same at phone width", async ({
  page,
  backend,
}) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await open(page, backend, "docs-site");
  const table = page.getByRole("table", {
    name: "Destinations refused by design",
  });
  await expect(table.getByRole("row")).toHaveCount(2);
  await expect(table).toContainText("192.0.2.50:51820");
  await expect(page.getByRole("link", { name: /IPv6 refusals/ })).toHaveCount(
    0,
  );
  const wide = await page.evaluate(
    () => document.documentElement.scrollWidth > window.innerWidth,
  );
  // eslint-disable-next-line e2e/awaited-read -- a layout measure read once after the list is shown
  expect(wide).toBe(false);
});

test("nothing shows when the last hour has no such record", async ({
  page,
  backend,
}) => {
  await backend.control.reset("lived-in");
  await backend.installClock(page);
  await backend.signIn(page);
  await page.goto("/workspaces/web-shop/network");
  await expect(
    page.getByRole("heading", { name: "Rules that apply" }),
  ).toBeVisible();
  await expect(
    page.getByRole("heading", { name: "Refused by design" }),
  ).toHaveCount(0);
});
