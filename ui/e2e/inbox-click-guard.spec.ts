// SPDX-License-Identifier: AGPL-3.0-or-later
// The click guard: Allow, Deny and the A and D keys count only on a row that has been drawn
// and has stayed in place for 0.5 s. A guest chooses when a request arrives, so each case moves the
// list under a pointer that stays where it is. The pointer is raw `page.mouse`, because Playwright's
// own `click` waits for the row to be stable and would hide the bug; the clock is Playwright's, so
// the 0.5 s is advanced by the test and not waited for.
import { fileURLToPath } from "node:url";
import type { APIRequestContext, Locator, Page } from "@playwright/test";
import { type Backend, expect, test } from "./fixture";
import { hostName } from "./support";

interface Rule {
  pattern: string;
}

async function patterns(
  request: APIRequestContext,
  backend: Backend,
): Promise<string[]> {
  const response = await request.get("/api/rules", {
    headers: { Authorization: `Bearer ${backend.token}` },
  });
  return ((await response.json()) as { rules: Rule[] }).rules.map(
    (r) => r.pattern,
  );
}

const rowFor = (page: Page, host: string): Locator =>
  page.locator("li.req", { has: hostName(page, host) });

const allowIn = (row: Locator): Locator =>
  row.getByRole("button", { name: /^Allow / });

async function ask(backend: Backend, host: string): Promise<void> {
  await backend.control.step({ do: "request", workspace: "demo", host });
}

/** Opens a page with the real 0.5 s wait and a clock the test advances by hand. */
async function open(page: Page, backend: Backend, path: string): Promise<void> {
  await backend.signIn(page);
  await page.addInitScript(() => {
    (globalThis as { __PUDDLE_SETTLE_MS__?: number }).__PUDDLE_SETTLE_MS__ =
      500;
  });
  await backend.installClock(page);
  await page.goto(path);
  await expect(page.locator("li.req").first()).toBeVisible();
  await page.clock.fastForward(600);
}

/** Where the centre of a button is, so the pointer can stay there while the list changes. */
async function centre(button: Locator): Promise<{ x: number; y: number }> {
  const box = await button.boundingBox();
  if (!box) throw new Error("the button has no box");
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

test.describe("the click guard", () => {
  test("a double-click on Allow decides one row, not the one that slid up under it", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "a.example.com");
    await ask(backend, "b.example.com");
    await open(page, backend, "/inbox");
    const top = await page
      .locator("li.req")
      .first()
      .getAttribute("data-request-id");
    const first = page.locator(`li.req[data-request-id="${top}"]`);
    const at = await centre(allowIn(first));
    const before = (await patterns(request, backend)).length;
    // A person's second click comes a beat after the first, once the list has already moved; a
    // single `dblclick` would put both inside one frame, before the answer redraws the list.
    await page.mouse.click(at.x, at.y);
    await expect(first).toHaveCount(0);
    await page.mouse.click(at.x, at.y);
    await expect(page.getByText("The list just moved")).toBeVisible();
    await expect
      .poll(async () => (await patterns(request, backend)).length)
      .toBe(before + 1);
  });

  test("a request that arrives where the last row was is not decided by the second click", async ({
    page,
    request,
    backend,
  }) => {
    await open(page, backend, "/inbox");
    const only = page.locator("li.req");
    await expect(only).toHaveCount(1);
    const at = await centre(allowIn(only));
    await page.mouse.click(at.x, at.y);
    await expect(only).toHaveCount(0);
    await ask(backend, "late.example.com");
    await expect(rowFor(page, "late.example.com")).toBeVisible();
    await page.mouse.click(at.x, at.y);
    await expect(page.getByText("The list just moved")).toBeVisible();
    // eslint-disable-next-line no-restricted-syntax -- one-shot read after the refusal line showed
    expect(await patterns(request, backend)).not.toContain("late.example.com");
    await page.clock.fastForward(600);
    await page.mouse.click(at.x, at.y);
    await expect
      .poll(() => patterns(request, backend))
      .toContain("late.example.com");
  });

  test("a row that moved on the workspace page takes no click until it has stood still", async ({
    page,
    request,
    backend,
  }) => {
    // The default scenario has a request for "demo" but no such workspace, so its page is empty;
    // this one is the default plus the workspace.
    await backend.control.reset(
      fileURLToPath(new URL("./fixtures/rule-sets.json", import.meta.url)),
    );
    await open(page, backend, "/workspaces/demo");
    const at = await centre(allowIn(page.locator("li.req").first()));
    const before = await patterns(request, backend);
    await ask(backend, "new.example.com");
    await expect(rowFor(page, "new.example.com")).toBeVisible();
    await page.mouse.click(at.x, at.y);
    await expect(page.getByText("The list just moved")).toBeVisible();
    // The refusal line above shows the click was handled, so this one read is not racing it.
    // eslint-disable-next-line no-restricted-syntax -- one-shot read after the refusal line showed
    expect(await patterns(request, backend)).toEqual(before);
    await page.clock.fastForward(600);
    await page.mouse.click(at.x, at.y);
    await expect
      .poll(async () =>
        (await patterns(request, backend)).filter((p) => !before.includes(p)),
      )
      .toHaveLength(1);
    await expect
      .poll(async () =>
        (await patterns(request, backend)).filter((p) => !before.includes(p)),
      )
      .toEqual(["new.example.com"]);
  });

  test("holding A decides one row", async ({ page, request, backend }) => {
    await ask(backend, "a.example.com");
    await ask(backend, "b.example.com");
    await open(page, backend, "/inbox");
    const before = (await patterns(request, backend)).length;
    await page.keyboard.down("a");
    for (let repeat = 0; repeat < 20; repeat += 1) {
      await page.keyboard.down("a");
    }
    await page.keyboard.up("a");
    await expect
      .poll(async () => (await patterns(request, backend)).length)
      .toBe(before + 1);
    await page.waitForTimeout(500);
    await expect
      .poll(async () => (await patterns(request, backend)).length)
      .toBe(before + 1);
  });
});
