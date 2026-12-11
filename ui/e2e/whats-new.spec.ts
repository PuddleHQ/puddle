// SPDX-License-Identifier: AGPL-3.0-or-later
// The one-time banner after an upgrade, against the real API on the fixture backend. The fixture
// is an unstamped build, so the health answer is changed on its way to the page to name a release;
// the last seen version is read and written through the real settings route. Nothing is fetched
// from GitHub: the banner only links the release's notes.
import type { Page } from "@playwright/test";
import { type Backend, expect, test } from "./fixture";
import {
  expectNoAxeViolations,
  saveGlobalSettings,
  smallTargets,
  staysEqual,
  staysEmpty,
  wraps,
} from "./support";

const RUNNING = "0.3.0";

/** Makes the page see a stamped build of `RUNNING`. */
async function runAs(page: Page) {
  await page.route("**/api/health", async (route) => {
    const res = await route.fetch();
    const body = (await res.json()) as Record<string, unknown>;
    await route.fulfill({
      response: res,
      json: { ...body, version: RUNNING, commit: "0123456ab" },
    });
  });
}

async function lastSeen(
  request: Parameters<typeof saveGlobalSettings>[0],
  backend: Backend,
) {
  const res = await request.get("/api/settings", {
    headers: { Authorization: `Bearer ${backend.token}` },
  });
  return ((await res.json()) as { ui: { last_seen_version: string | null } }).ui
    .last_seen_version;
}

const banner = (page: Page) =>
  page.getByRole("status").filter({ hasText: "Puddle updated to" });

/** The banner on screen, as a list so `staysEmpty` can watch it stay away. */
const shown = (page: Page) => async () =>
  (await banner(page).count()) > 0 ? ["the banner is shown"] : [];

test.describe("the what's new banner", () => {
  test("shows once after an upgrade, links the release notes, and is gone after Dismiss and on the next launch", async ({
    page,
    backend,
    request,
  }) => {
    await runAs(page);
    const saved = await saveGlobalSettings(request, backend.token, {
      ui: { last_seen_version: "0.2.1" },
    });
    expect(saved.ok()).toBe(true);
    await backend.signIn(page);
    await page.goto("/workspaces");
    await expect(banner(page)).toHaveText(
      /Puddle updated to 0\.3\.0\.\s*See what's new\s*Dismiss/,
    );
    await expect(
      banner(page).getByRole("link", { name: "See what's new" }),
    ).toHaveAttribute(
      "href",
      "https://github.com/PuddleHQ/puddle/releases/tag/v0.3.0",
    );
    // Recorded as soon as it was shown.
    await expect.poll(() => lastSeen(request, backend)).toBe(RUNNING);

    await page.reload();
    await expect(
      page.getByRole("heading", { level: 1, name: "Workspaces" }),
    ).toBeVisible();
    await staysEmpty(page, shown(page));

    // Shown again after another upgrade, and gone once dismissed.
    await saveGlobalSettings(request, backend.token, {
      ui: { last_seen_version: "0.2.1" },
    });
    await page.reload();
    await banner(page).getByRole("button", { name: "Dismiss" }).click();
    await expect(banner(page)).toHaveCount(0);
  });

  test("shows after the first upgrade from a build that stored no version (the first run is through, nothing stored)", async ({
    page,
    backend,
    request,
  }) => {
    await runAs(page);
    await expect.poll(() => lastSeen(request, backend)).toBeNull();
    await backend.signIn(page);
    await page.goto("/workspaces");
    await expect(banner(page)).toHaveText(
      /Puddle updated to 0\.3\.0\.\s*See what's new\s*Dismiss/,
    );
    await expect.poll(() => lastSeen(request, backend)).toBe(RUNNING);
    await page.reload();
    await expect(
      page.getByRole("heading", { level: 1, name: "Workspaces" }),
    ).toBeVisible();
    await staysEmpty(page, shown(page));
  });

  test("a fresh install and a downgrade show nothing", async ({
    page,
    backend,
    request,
  }) => {
    await runAs(page);
    // A fresh install has not been through the first-run flow yet.
    const reopened = await request.put("/api/first-run", {
      headers: { Authorization: `Bearer ${backend.token}` },
      data: { completed: false },
    });
    expect(reopened.ok()).toBe(true);
    await backend.signIn(page);
    await page.goto("/workspaces");
    // A fresh install: nothing shown, the version is remembered.
    await expect.poll(() => lastSeen(request, backend)).toBe(RUNNING);
    await staysEmpty(page, shown(page));

    await saveGlobalSettings(request, backend.token, {
      ui: { last_seen_version: "0.4.0" },
    });
    await page.reload();
    await expect.poll(() => lastSeen(request, backend)).toBe(RUNNING);
    await staysEmpty(page, shown(page));
  });

  test("is readable, its targets are big enough and nothing wraps at 390 px at the largest text size", async ({
    page,
    backend,
    request,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await runAs(page);
    await saveGlobalSettings(request, backend.token, {
      ui: { last_seen_version: "0.2.1" },
    });
    await backend.signIn(page);
    await page.goto("/workspaces");
    await expect(banner(page)).toBeVisible();
    await expectNoAxeViolations(page);
    await staysEmpty(page, () => smallTargets(page, ".whats-new"));
    await page.evaluate(() => {
      document.documentElement.style.fontSize = "200%";
    });
    await staysEmpty(page, () => wraps(page, ".whats-new"));
    // The page under the banner (/workspaces) is wider than 390 px at this size on its own, so what is checked is the banner:
    // its box stays inside the viewport and holds all its content.
    await staysEqual(
      page,
      () =>
        page.evaluate(() => {
          const el = document.querySelector(".whats-new");
          if (!el) return "the banner is gone";
          const box = el.getBoundingClientRect();
          const out = [...el.querySelectorAll("*")].filter(
            (child) =>
              child.getBoundingClientRect().right >
              document.documentElement.clientWidth + 0.5,
          ).length;
          return {
            spills: el.scrollWidth - el.clientWidth,
            right: Math.round(box.right),
            width: document.documentElement.clientWidth,
            out,
          };
        }),
      { spills: 0, right: 390, width: 390, out: 0 },
      "the banner sticks out sideways",
    );
  });
});
