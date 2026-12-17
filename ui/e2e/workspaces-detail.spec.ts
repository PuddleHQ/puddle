// SPDX-License-Identifier: AGPL-3.0-or-later
// The workspace screens against the real API on the fixture backend (fake workspace service).
// Every test starts from the `lived-in` scenario on its worker's own backend: web-shop running,
// docs-site stopped with unsaved work, data-tools never started, and requests waiting for each.
// Operations finish at once unless a test holds them (`hold_workspaces`) to look at the busy
// state; the page clock is the fixture's.
// Deleting, the detail page, renaming and the network tab.
import type { Page } from "@playwright/test";
import { slowdown } from "./cpu-throttle.ts";
import { expect, test } from "./fixture";
import {
  expectNoAxeViolations,
  settled,
  staysEqual,
  staysFalse,
} from "./support";
import {
  auth,
  card,
  installReset,
  nameLink,
  openDetail,
  openList,
  pendingCount,
  pendingFor,
  scriptUntilShown,
  toast,
  workspaceList,
} from "./workspaces-support";

installReset();

test.describe("ids and deleted workspaces", () => {
  test("the header's Copy id button copies the id", async ({
    page,
    context,
    backend,
    browserName,
  }) => {
    // WebKit has no clipboard permissions to grant, so it checks the button and not the clipboard.
    const clipboard = browserName === "chromium";
    if (clipboard) {
      await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    }
    await openDetail(page, backend, "web-shop");
    await page.getByRole("button", { name: "Copy id" }).click();
    await expect(page.getByRole("button", { name: "Copied" })).toBeVisible();
    if (clipboard) {
      await expect
        .poll(() => page.evaluate(() => navigator.clipboard.readText()))
        .toBe("web-shop");
    }
  });
  test("Activity names a deleted workspace by its kept name or id, then (deleted)", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "docs-site", "settings");
    await page.getByRole("button", { name: "Delete workspace…" }).click();
    const dialog = page.getByRole("alertdialog", { name: "Delete docs-site?" });
    await dialog.getByRole("checkbox").click();
    await dialog.getByRole("button", { name: "Delete workspace" }).click();
    await expect(page).toHaveURL(/\/workspaces$/);
    await page.goto("/activity?workspace=docs-site&range=all");
    await expect(
      page.getByLabel("Workspace").locator("option:checked"),
    ).toHaveText(/\(deleted\)$/);
    await expect(
      page.locator("tbody tr.row td:nth-child(2)").first(),
    ).toHaveText(/\(deleted\)$/);
  });
});

test.describe("deleting", () => {
  test("lists what would be lost and needs the box ticked", async ({
    page,
    request,
    backend,
  }) => {
    await openDetail(page, backend, "docs-site", "settings");
    await page.getByRole("button", { name: "Delete workspace…" }).click();
    const dialog = page.getByRole("alertdialog", { name: "Delete docs-site?" });
    await expect(dialog).toContainText("Uncommitted changes");
    await expect(dialog).toContainText("M content/intro.md");
    await expect(dialog).toContainText("?? drafts/launch.md");
    await expect(dialog).toContainText("3f2a9c1 Rewrite the intro");
    await expect(dialog).toContainText("stash@{0}");
    await expect(dialog).toContainText("scratch");
    await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
    await dialog
      .getByRole("button", { name: "About the unsaved work check" })
      .click();
    await expect(
      page.getByRole("dialog", { name: "About the unsaved work check" }),
    ).toHaveText("Git-ignored files are not checked.");
    await page.keyboard.press("Escape");
    await expect(dialog).toBeVisible();
    const remove = dialog.getByRole("button", { name: "Delete workspace" });
    await expect(remove).toBeDisabled();
    await dialog
      .getByRole("checkbox", { name: /I understand this work will be lost/ })
      .click();
    await expect(remove).toBeEnabled();
    await remove.click();
    await expect(toast(page, "Deleted docs-site.")).toBeVisible();
    await expect(page).toHaveURL(/\/workspaces$/);
    await expect(page.getByRole("article")).toHaveCount(2);
    // eslint-disable-next-line e2e/awaited-read -- waits for the write or removal the step above causes, not an absence that must hold
    await expect
      .poll(async () =>
        (await workspaceList(request, backend)).some(
          (w) => w.name === "docs-site",
        ),
      )
      .toBe(false);
  });

  test("Cancel deletes nothing and returns to the button", async ({
    page,
    request,
    backend,
  }) => {
    await openDetail(page, backend, "docs-site", "settings");
    const button = page.getByRole("button", { name: "Delete workspace…" });
    await button.click();
    await page
      .getByRole("alertdialog")
      .getByRole("button", { name: "Cancel" })
      .click();
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
    await expect(button).toBeFocused();
    await staysEqual(
      page,
      async () => (await workspaceList(request, backend)).length,
      3,
    );
  });

  test("Cancel and Escape do nothing while the delete request is out, and its failure shows in the dialog", async ({
    page,
    request,
    backend,
  }) => {
    await openDetail(page, backend, "data-tools", "settings");
    // Hold the request itself: the service answers a delete at once, so only the page can keep it out.
    let release: () => void = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    await page.route("**/api/workspaces/data-tools", async (route) => {
      if (route.request().method() !== "DELETE") return route.fallback();
      await held;
      await route.fulfill({
        status: 500,
        contentType: "application/json",
        body: JSON.stringify({
          error: "internal",
          message: "the volume is in use",
        }),
      });
    });
    await page.getByRole("button", { name: "Delete workspace…" }).click();
    const dialog = page.getByRole("alertdialog");
    await dialog.getByRole("checkbox").click();
    await dialog.getByRole("button", { name: "Delete workspace" }).click();
    const cancel = dialog.getByRole("button", { name: "Cancel" });
    await expect(cancel).toBeDisabled();
    await page.keyboard.press("Escape");
    await expect(dialog).toBeVisible();
    release();
    await expect(dialog.getByRole("alert")).toContainText(
      "The volume is in use.",
    );
    await expect(cancel).toBeEnabled();
    await cancel.click();
    await expect(dialog).toHaveCount(0);
    await staysEqual(
      page,
      async () =>
        (await workspaceList(request, backend)).some(
          (w) => w.name === "data-tools",
        ),
      true,
    );
  });

  test("work that changed after the check is shown again, and the delete waits for a new yes", async ({
    page,
    request,
    backend,
  }) => {
    await openDetail(page, backend, "docs-site", "settings");
    await page.getByRole("button", { name: "Delete workspace…" }).click();
    const dialog = page.getByRole("alertdialog", { name: "Delete docs-site?" });
    await expect(dialog).toContainText("M content/intro.md");
    const remove = dialog.getByRole("button", { name: "Delete workspace" });
    const understood = dialog.getByRole("checkbox", {
      name: /I understand this work will be lost/,
    });
    await understood.click();
    await expect(remove).toBeEnabled();
    // The unsaved work changes after the dialog listed it and before the confirmation.
    await backend.control.step({
      do: "change_unsaved_work",
      workspace: "docs-site",
      other: ["scratch", "notes/after-the-check.md"],
    });
    await remove.click();
    await expect(dialog.getByRole("alert")).toHaveText(
      "Docs-site has changed since it was checked; check it again.",
    );
    await expect(dialog).toContainText("notes/after-the-check.md");
    await expect(understood).not.toBeChecked();
    await expect(remove).toBeDisabled();
    await expect
      .poll(async () =>
        (await workspaceList(request, backend)).some(
          (w) => w.name === "docs-site",
        ),
      )
      .toBe(true);
    // A yes to the new list deletes.
    await understood.click();
    await remove.click();
    await expect(toast(page, "Deleted docs-site.")).toBeVisible();
  });

  test("a clean workspace says so, and still asks", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "data-tools", "settings");
    await page.getByRole("button", { name: "Delete workspace…" }).click();
    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toContainText(
      "No uncommitted changes, unpushed commits or stashes.",
    );
    await expect(
      dialog.getByRole("button", { name: "Delete workspace" }),
    ).toBeDisabled();
    await dialog.getByRole("checkbox", { name: /Delete data-tools/ }).click();
    await dialog.getByRole("button", { name: "Delete workspace" }).click();
    await expect(toast(page, "Deleted data-tools.")).toBeVisible();
  });

  test("a running workspace is stopped and deleted in one flow", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop", "settings");
    await page.getByRole("button", { name: "Delete workspace…" }).click();
    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toContainText("Deleting stops it first.");
    await dialog.getByRole("checkbox").check();
    await dialog
      .getByRole("button", { name: "Stop and delete workspace" })
      .click();
    await expect(toast(page, "Deleting web-shop.")).toBeVisible();
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
  });

  test("a stop that fails stays in the delete dialog and the workspace stays", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop", "settings");
    await backend.control.step({
      do: "fail_workspace",
      operation: "stop",
      reason: "the guest did not answer",
    });
    await page.getByRole("button", { name: "Delete workspace…" }).click();
    const dialog = page.getByRole("alertdialog");
    await dialog.getByRole("checkbox").check();
    await dialog
      .getByRole("button", { name: "Stop and delete workspace" })
      .click();
    await expect(dialog.getByRole("alert")).toContainText(
      "the guest did not answer",
    );
    await expect(
      dialog.getByRole("button", { name: "Stop and delete workspace" }),
    ).toBeEnabled();
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await expect(page.getByText("Running").first()).toBeVisible();
  });

  test("a delete that fails says why and the workspace stays", async ({
    page,
    request,
    backend,
  }) => {
    await openDetail(page, backend, "data-tools", "settings");
    await backend.control.step({
      do: "fail_workspace",
      operation: "delete",
      reason: "the volume is in use",
    });
    await page.getByRole("button", { name: "Delete workspace…" }).click();
    const dialog = page.getByRole("alertdialog");
    await dialog.getByRole("checkbox").click();
    await dialog.getByRole("button", { name: "Delete workspace" }).click();
    await expect(
      toast(page, "Deleting data-tools failed: the volume is in use"),
    ).toBeVisible();
    await expect(
      page.getByRole("heading", { level: 1, name: "data-tools" }),
    ).toBeVisible();
    await expect
      .poll(async () =>
        (await workspaceList(request, backend)).some(
          (w) => w.name === "data-tools",
        ),
      )
      .toBe(true);
  });

  test("deleted from elsewhere takes the open page back to the list", async ({
    page,
    request,
    backend,
  }) => {
    await openDetail(page, backend, "data-tools");
    const check = await request.get("/api/workspaces/data-tools/delete-check", {
      headers: auth(backend),
    });
    expect(check.ok(), `delete-check answered ${check.status()}`).toBe(true);
    const { fingerprint } = (await check.json()) as { fingerprint: string };
    const removed = await request.delete("/api/workspaces/data-tools", {
      headers: auth(backend),
      data: { confirm: true, fingerprint },
    });
    expect(removed.ok(), `delete answered ${removed.status()}`).toBe(true);
    // Only the event can do this: the list polls every 60 s. 15 s is the starved browser's ceiling; the
    // whole test took 5 to 10 s there.
    await expect(page).toHaveURL(/\/workspaces$/, {
      timeout: 15_000 * slowdown(),
    });
    await expect(page.getByRole("article")).toHaveCount(2);
  });

  test("an unknown workspace says so", async ({ page, backend }) => {
    await backend.installClock(page);
    await backend.signIn(page);
    await page.goto("/workspaces/nope");
    await expect(
      page.getByRole("heading", { name: "No such workspace" }),
    ).toBeVisible();
    await page.getByRole("link", { name: "Back to the workspaces" }).click();
    await expect(page).toHaveURL(/\/workspaces$/);
  });
});

test.describe("the detail page", () => {
  test("overview: five tabs, what waits and what the workspace holds, with no id and no state row", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop");
    const tabs = page.getByRole("navigation", { name: "Workspace sections" });
    await expect(tabs.getByRole("link")).toHaveText([
      /Overview/,
      /Terminal/,
      /Network/,
      /Git/,
      /Settings/,
    ]);
    await expect(tabs.getByRole("link", { name: /Overview/ })).toHaveAttribute(
      "aria-current",
      "page",
    );
    await expect(
      page.getByRole("heading", { name: /Waiting for you/ }),
    ).toBeVisible();
    await expect(page.getByRole("button", { name: "Copy id" })).toBeVisible();
    await expect(page.getByText("State", { exact: true })).toHaveCount(0);
    await expect(
      page.getByRole("heading", { name: "Delete workspace" }),
    ).toHaveCount(0);
  });

  test("the settings tab is one table with Advanced and Danger groups, and a dropdown that shows only its value", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop", "settings");
    const table = page.getByRole("table", { name: "Settings of web-shop" });
    await expect(table).toBeVisible();
    await expect(
      table.getByRole("columnheader", { name: "Advanced" }),
    ).toBeVisible();
    await expect(
      table.getByRole("columnheader", { name: "Danger" }),
    ).toBeVisible();
    const link = page.getByRole("link", { name: "Ports" });
    await expect(link).toBeVisible();
    const memory = page.getByLabel("Memory", { exact: true });
    await expect(memory).toBeVisible();
    await expect(memory.locator("option")).not.toContainText([
      /Use the global/,
    ]);
    // The text of a value is not cut off: the select is as wide as its longest option needs.
    const select = page.getByLabel("Allow direct SSH", { exact: true });
    await settled(page);
    await expect
      .poll(() =>
        select.evaluate((el) => {
          const s = el as HTMLSelectElement;
          const ctx = document.createElement("canvas").getContext("2d");
          if (!ctx) return -1;
          const style = getComputedStyle(s);
          ctx.font = style.font;
          const widest = Math.max(
            ...[...s.options].map((o) => ctx.measureText(o.text).width),
          );
          return s.getBoundingClientRect().width - widest;
        }),
      )
      .toBeGreaterThanOrEqual(0);
  });

  test("a kill by the out-of-memory killer shows a notice that links to the memory setting", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop");
    const notice = page.getByRole("alert");
    await scriptUntilShown(backend, "oom", notice);
    await expect(notice).toContainText("Out of memory");
    await expect(notice).toContainText("node");
    await expect(notice).toContainText("process 4242");
    await notice.getByRole("link", { name: "Change memory" }).click();
    await expect(page).toHaveURL(/\/workspaces\/web-shop\/settings$/);
    await page.getByRole("link", { name: "Overview" }).click();
    await expect(page.getByRole("alert")).toContainText("Out of memory");
    await page.getByRole("button", { name: "Dismiss", exact: true }).click();
    await expect(page.getByRole("alert")).toHaveCount(0);
  });

  test("the card on the list flags the kill too", async ({ page, backend }) => {
    await openList(page, backend);
    const web = card(page, "web-shop");
    await scriptUntilShown(backend, "oom", web.getByText("Out of memory"));
    await expect(web).toContainText("Out of memory");
  });

  test("the image and the disk sit behind a Details disclosure that starts closed and opens from the keyboard", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop", "settings");
    const summary = page.getByText("Image, disk size and disk space.");
    await expect(page.getByText("Details", { exact: true })).toBeVisible();
    await expect(summary).toBeVisible();
    const reclaim = page.getByRole("button", { name: "Reclaim space" });
    await expect(reclaim).toBeHidden();
    // The summary is a focusable disclosure: Space or Enter opens it, and the controls inside are reachable.
    await page.locator("summary", { hasText: "Details" }).focus();
    await page.keyboard.press("Enter");
    await expect(reclaim).toBeVisible();
    await expect(page.locator("dt", { hasText: /^Image$/ })).toBeVisible();
    await expect(page.locator("dt", { hasText: /^Disk$/ })).toBeVisible();
    await page.keyboard.press("Enter");
    await expect(reclaim).toBeHidden();
    // Start folder and Run as stay outside the disclosure.
    await expect(
      page.getByRole("textbox", { name: "Start folder" }),
    ).toBeVisible();
  });

  test("the open Details block fits at 390 px wide without a sideways scroll", async ({
    page,
    backend,
  }) => {
    await page.setViewportSize({ width: 390, height: 800 });
    await openDetail(page, backend, "web-shop", "settings");
    await page.locator("summary", { hasText: "Details" }).click();
    await expect(
      page.getByRole("button", { name: "Reclaim space" }),
    ).toBeVisible();
    await expect
      .poll(() =>
        page.evaluate(
          () => document.documentElement.scrollWidth <= window.innerWidth,
        ),
      )
      .toBe(true);
  });

  test("a link to #details opens the disclosure", async ({ page, backend }) => {
    await openDetail(page, backend, "web-shop", "settings");
    await page.goto(`${page.url()}#details`);
    await expect(
      page.getByRole("button", { name: "Reclaim space" }),
    ).toBeVisible();
  });

  test("reclaim space runs and reports", async ({ page, backend }) => {
    await openDetail(page, backend, "web-shop", "settings");
    await backend.control.step({ do: "hold_workspaces" });
    await page.getByText("Image, disk size and disk space.").click();
    await page.getByRole("button", { name: "Reclaim space" }).click();
    await expect(
      page.getByRole("status").filter({ hasText: "Reclaiming" }),
    ).toBeVisible();
    await backend.control.step({ do: "release_workspaces" });
    await expect(
      toast(page, "Reclaimed free space on web-shop."),
    ).toBeVisible();
  });

  test("Environment, Shell init, SSH agent and Ports are pages under Settings, and the old addresses lead to them", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop", "settings");
    for (const name of ["Environment", "Shell init", "SSH agent", "Ports"]) {
      await page
        .getByRole("navigation", { name: "Workspace settings" })
        .getByRole("link", { name })
        .click();
      await expect(page.getByRole("heading", { level: 2, name })).toBeVisible();
      await expect(
        page
          .getByRole("navigation", { name: "Workspace settings" })
          .getByRole("link", { name }),
      ).toHaveAttribute("aria-current", "page");
      await expect(
        page
          .getByRole("navigation", { name: "Workspace sections" })
          .getByRole("link", { name: "Settings" }),
      ).toHaveAttribute("aria-current", "page");
    }
    await page.goto("/workspaces/web-shop/ports");
    await expect(page).toHaveURL(/\/workspaces\/web-shop\/settings\/ports$/);
    await page.goto("/workspaces/web-shop/environment");
    await expect(page).toHaveURL(
      /\/workspaces\/web-shop\/settings\/environment$/,
    );
  });

  test("each control that left the Settings table is at its new page, and an old anchor leads there", async ({
    page,
    backend,
  }) => {
    const moved: [string, RegExp, string][] = [
      [
        "settings#local-destinations",
        /\/workspaces\/web-shop\/network#local-destinations$/,
        "This computer (loopback)",
      ],
      [
        "settings#port-forwarding",
        /\/workspaces\/web-shop\/settings\/ports#port-forwarding$/,
        "Forward new ports to this computer on their own",
      ],
      [
        "settings#editor",
        /\/workspaces\/web-shop\/settings\/editor#editor$/,
        "Pages reading the clipboard",
      ],
    ];
    await openDetail(page, backend, "web-shop", "settings");
    for (const [from, url, label] of moved) {
      await page.goto(`/workspaces/web-shop/${from}`);
      await expect(page).toHaveURL(url);
      await expect(page.getByLabel(label, { exact: true })).toBeVisible();
    }
    // Reached from the list, the rest are where they were put, and none is on General any more.
    await page.goto("/workspaces/web-shop/settings/credentials");
    await expect(
      page.getByLabel("Keep logins made in this workspace", { exact: true }),
    ).toBeVisible();
    await expect(
      page.getByLabel("Warn when a tool sends a token of its own"),
    ).toBeVisible();
    await expect(
      page.getByRole("heading", { name: "Kept logins" }),
    ).toBeVisible();
    await page.goto("/workspaces/web-shop/settings/editor");
    for (const label of [
      "Editor colour theme",
      "Font size (pixels)",
      "Extensions to install",
      "Key bindings",
      "Custom editor settings",
    ]) {
      await expect(page.getByLabel(label)).toBeVisible();
    }
    await page.goto("/workspaces/web-shop/network");
    await expect(
      page.getByRole("combobox", { name: "Which hosts to decrypt" }),
    ).toBeVisible();
    await expect(
      page.getByRole("group", {
        name: "Hosts a tool refused Puddle's certificate for",
      }),
    ).toBeVisible();
    await page.goto("/workspaces/web-shop/settings");
    await expect(page.getByLabel("Memory", { exact: true })).toBeVisible();
    for (const label of [
      "This computer (loopback)",
      "Pages reading the clipboard",
      "Keep logins made in this workspace",
      "Editor colour theme",
      "Which hosts to decrypt",
    ]) {
      await expect(page.getByLabel(label)).toHaveCount(0);
    }
  });

  test("start and stop work from the detail page", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "docs-site");
    await page.getByRole("button", { name: "Start docs-site" }).click();
    await expect(toast(page, "docs-site is running.")).toBeVisible();
    await page.getByRole("button", { name: "Stop docs-site" }).click();
    await expect(toast(page, "Stopped docs-site.")).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Start docs-site" }),
    ).toBeEnabled();
  });
});

test.describe("renaming", () => {
  const rename = (page: Page) => page.getByRole("button", { name: /^Rename / });
  const dialog = (page: Page) =>
    page.getByRole("dialog", { name: "Rename workspace" });

  test("a running workspace is renamed from its page and keeps its id, name, state and disk", async ({
    page,
    backend,
    request,
  }) => {
    await openDetail(page, backend, "web-shop");
    await rename(page).click();
    const form = dialog(page);
    await expect(form.getByLabel("Name")).toHaveValue("web-shop");
    await expect(form).not.toContainText("Display name only");
    await form.getByLabel("Name").fill("  Web shop (prod) ");
    await form.getByRole("button", { name: "Save" }).click();
    await expect(form).toHaveCount(0);
    await expect(toast(page, "Renamed to Web shop (prod).")).toBeVisible();
    await expect(
      page.getByRole("heading", { level: 1, name: "Web shop (prod)" }),
    ).toBeVisible();
    // Still running, still the same address, and the id is on the overview.
    await expect(page).toHaveURL(/\/workspaces\/web-shop$/);
    await expect(page.getByText("Running").first()).toBeVisible();
    await expect(page.getByRole("button", { name: "Copy id" })).toBeVisible();
    const found = (await workspaceList(request, backend)).find(
      (w) => w.id === "web-shop",
    );
    expect(found).toMatchObject({
      id: "web-shop",
      name: "Web shop (prod)",
      status: "running",
      busy: null,
    });
    // The list shows it too.
    await page
      .locator("#main")
      .getByRole("link", { name: "Workspaces", exact: true })
      .click();
    await expect(card(page, "Web shop (prod)")).toBeVisible();
    await expect(card(page, "web-shop")).toHaveCount(0);
    await expect(
      card(page, "Web shop (prod)").getByRole("button", {
        name: "Connect to Web shop (prod)",
      }),
    ).toBeVisible();
  });

  test("the name goes into the words the page says about the workspace", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "docs-site");
    await rename(page).click();
    await dialog(page).getByLabel("Name").fill("Handbook");
    await dialog(page).getByRole("button", { name: "Save" }).click();
    await expect(toast(page, "Renamed to Handbook.")).toBeVisible();
    await page.getByRole("button", { name: "Start Handbook" }).click();
    await expect(toast(page, "Handbook is running.")).toBeVisible();
    await page.getByRole("button", { name: "Stop Handbook" }).click();
    await expect(toast(page, "Stopped Handbook.")).toBeVisible();
  });

  test("a name another workspace has is refused as you type, ignoring case, and by the service if it slips through", async ({
    page,
    backend,
    request,
  }) => {
    await openDetail(page, backend, "web-shop");
    await rename(page).click();
    const form = dialog(page);
    await form.getByLabel("Name").fill("DOCS-SITE");
    await expect(form.getByRole("alert")).toContainText(
      'Another workspace is already called "docs-site".',
    );
    await form.getByRole("button", { name: "Save" }).click();
    await staysFalse(page, () => form.isHidden(), "the refused dialog closed");
    // Another window names a workspace the page has not heard of yet: the service says no, in
    // the dialog, and the page then reads the list again.
    const raced = await request.patch("/api/workspaces/data-tools", {
      headers: auth(backend),
      data: { name: "Racing" },
    });
    expect(raced.status()).toBe(200);
    await form.getByLabel("Name").fill("racing");
    // Normally the page has not heard yet and the service refuses; if its poll ran first, the form
    // refuses as you type. Either way the dialog says so and stays open.
    await form.getByRole("button", { name: "Save" }).click();
    await expect(form.getByRole("alert")).toContainText(
      /already called "?Racing/i,
    );
    await expect(form).toBeVisible();
    // The workspace's own name is free for it.
    await form.getByLabel("Name").fill("web-shop");
    await expect(form.getByRole("alert")).toHaveCount(0);
  });

  test("a name of spaces, capitals and other scripts is created, shown and renamed, and every address keeps the id", async ({
    page,
    backend,
    request,
  }) => {
    await openList(page, backend);
    await page.getByRole("button", { name: "New workspace" }).first().click();
    const create = page.getByRole("region", { name: "New workspace" });
    await create
      .getByLabel("Git repository (HTTPS)")
      .fill("https://github.com/acme/shop.git");
    await create.getByLabel("Name").fill("Shop API \u00fc");
    await create.getByRole("button", { name: "Create workspace" }).click();
    await expect(create).toHaveCount(0);
    await expect(toast(page, "Created Shop API \u00fc.")).toBeVisible();
    await expect(card(page, "Shop API \u00fc")).toBeVisible();
    const made = (await workspaceList(request, backend)).find(
      (w) => w.name === "Shop API \u00fc",
    );
    expect(made?.id).toBe("shop-api");
    // The page's address and the overview use the id; the heading uses the name.
    await card(page, "Shop API \u00fc")
      .getByRole("link", { name: "Shop API \u00fc", exact: true })
      .click();
    await expect(page).toHaveURL(/\/workspaces\/shop-api$/);
    await expect(
      page.getByRole("heading", { level: 1, name: "Shop API \u00fc" }),
    ).toBeVisible();
    await expect(page.getByRole("button", { name: "Copy id" })).toHaveAttribute(
      "title",
      /shop-api/,
    );
    // Renaming changes the name and nothing else, and the address survives.
    await rename(page).click();
    const form = dialog(page);
    await expect(form.getByLabel("Name")).toHaveValue("Shop API \u00fc");
    await form.getByLabel("Name").fill("  Kiosk \u00c4pp 2  ");
    await form.getByRole("button", { name: "Save" }).click();
    await expect(toast(page, "Renamed to Kiosk \u00c4pp 2.")).toBeVisible();
    await expect(
      page.getByRole("heading", { level: 1, name: "Kiosk \u00c4pp 2" }),
    ).toBeVisible();
    await expect(page).toHaveURL(/\/workspaces\/shop-api$/);
    const renamed = (await workspaceList(request, backend)).find(
      (w) => w.id === "shop-api",
    );
    expect(renamed).toMatchObject({ id: "shop-api", name: "Kiosk \u00c4pp 2" });
    expect(renamed).not.toHaveProperty("display_name");
    // The old name is free at once, and the same name in other case is a clash.
    await rename(page).click();
    await dialog(page).getByLabel("Name").fill("DOCS-SITE");
    await expect(dialog(page).getByRole("alert")).toContainText(
      'Another workspace is already called "docs-site".',
    );
  });

  test("a rename is not offered while a workspace is being created", async ({
    page,
    backend,
  }) => {
    await openList(page, backend);
    await backend.control.step({ do: "hold_workspaces" });
    await page.getByRole("button", { name: "New workspace" }).first().click();
    const create = page.getByRole("region", { name: "New workspace" });
    await create
      .getByLabel("Git repository (HTTPS)")
      .fill("https://github.com/acme/slow.git");
    await create.getByRole("button", { name: "Create workspace" }).click();
    await expect(card(page, "slow")).toContainText("Creating");
    await nameLink(card(page, "slow"), "slow").click();
    await expect(
      page.getByRole("button", { name: "Rename slow" }),
    ).toBeDisabled();
    await backend.control.step({ do: "release_workspaces" });
    await expect(
      page.getByRole("button", { name: "Rename slow" }),
    ).toBeEnabled();
  });

  test("keyboard only: Enter opens it, Enter saves, Escape cancels and focus returns to the button", async ({
    page,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop");
    await rename(page).focus();
    await page.keyboard.press("Enter");
    await expect(dialog(page).getByLabel("Name")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(dialog(page)).toHaveCount(0);
    await expect(rename(page)).toBeFocused();
    await page.keyboard.press("Enter");
    // Focus moves into the field a moment after the dialog is drawn; keys sent before that land on
    // the Rename button (a space clicks it) and the typed text is lost.
    await expect(dialog(page).getByLabel("Name")).toBeFocused();
    await page.keyboard.press("ControlOrMeta+A");
    await page.keyboard.type("Shop two");
    await page.keyboard.press("Enter");
    await expect(
      page.getByRole("heading", { level: 1, name: "Shop two" }),
    ).toBeVisible();
  });

  for (const scheme of ["light", "dark"] as const) {
    test(`axe finds nothing in ${scheme}: the rename dialog, with and without a refusal`, async ({
      page,
      backend,
    }) => {
      await page.emulateMedia({ colorScheme: scheme });
      await openDetail(page, backend, "web-shop");
      await rename(page).click();
      await expect(dialog(page)).toBeVisible();
      await expectNoAxeViolations(page, "rename dialog");
      await dialog(page).getByLabel("Name").fill("docs-site");
      await expect(dialog(page).getByRole("alert")).toBeVisible();
      await expectNoAxeViolations(page, "rename refused");
    });
  }
});

test.describe("the network tab", () => {
  test("shows this workspace's waiting requests and the rules that apply", async ({
    page,
    request,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop");
    const waiting = page.locator("li.req");
    const count = await pendingFor(request, backend, "web-shop");
    // eslint-disable-next-line e2e/awaited-read -- a seed count held by the fixture backend
    expect(count).toBeGreaterThan(0);
    await expect(waiting).toHaveCount(count);
    for (const text of await waiting.allTextContents())
      expect(text).toContain("web-shop");
    await expect(
      page.getByText("api.stripe-sandbox.example.com").first(),
    ).toBeVisible();
    await expect(
      page
        .getByRole("navigation", { name: "Workspace sections" })
        .getByRole("link", { name: /Overview/ }),
    ).toContainText(new RegExp(`\\b${count}\\b`));
    await page
      .getByRole("navigation", { name: "Workspace sections" })
      .getByRole("link", { name: "Network" })
      .click();
    await expect(page.locator("li.req")).toHaveCount(0);
    await expect(
      page.getByRole("link", { name: "Decide on the Overview" }),
    ).toBeVisible();
    const rules = page.getByRole("table", { name: "Rules" });
    await expect(rules).toContainText("registry.npmjs.org"); // for every workspace
    await expect(rules).toContainText("api.example.com");
    await expect(rules).not.toContainText("ads.example.net"); // docs-site's rule
    await expect(rules.getByRole("button")).toHaveCount(0);
  });

  test("a decision made here removes the row, counts down the tab and can be undone", async ({
    page,
    request,
    backend,
  }) => {
    await openDetail(page, backend, "docs-site");
    const rows = page.locator("li.req");
    const n = await pendingFor(request, backend, "docs-site");
    // eslint-disable-next-line e2e/awaited-read -- a seed count held by the fixture backend
    expect(n).toBeGreaterThan(0);
    await expect(rows).toHaveCount(n);
    const total = await pendingCount(request, backend);
    await rows
      .first()
      .getByRole("button", { name: /^Allow/ })
      .first()
      .click();
    await expect(rows).toHaveCount(n - 1);
    await expect(toast(page, /^Allowed/)).toBeVisible();
    await expect.poll(() => pendingCount(request, backend)).toBe(total - 1);
    await page.getByRole("button", { name: "Undo" }).click();
    await expect(toast(page, /Undone/)).toBeVisible();
    await expect(rows).toHaveCount(n);
    await expect.poll(() => pendingCount(request, backend)).toBe(total);
  });

  test("Allow all decides every request of the workspace after a confirm and leaves the others", async ({
    page,
    request,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop");
    const rows = page.locator("li.req");
    // web-shop has three requests waiting in the default scenario.
    const mine = 3;
    await expect(rows).toHaveCount(mine);
    const total = await pendingCount(request, backend);
    await page.getByRole("button", { name: "Allow all" }).click();
    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toContainText(`Allow all ${mine} requests?`);
    await dialog.getByRole("button", { name: "Allow all" }).click();
    await expect(
      page.getByText("Nothing is waiting for web-shop."),
    ).toBeVisible();
    await expect(
      toast(page, `Allowed ${mine} requests for web-shop.`),
    ).toBeVisible();
    await expect.poll(() => pendingCount(request, backend)).toBe(total - mine);
  });

  test("Deny all decides every request of the workspace after a confirm", async ({
    page,
    request,
    backend,
  }) => {
    await openDetail(page, backend, "web-shop");
    const rows = page.locator("li.req");
    const mine = 3;
    await expect(rows).toHaveCount(mine);
    const total = await pendingCount(request, backend);
    await page.getByRole("button", { name: "Deny all" }).click();
    await page
      .getByRole("alertdialog")
      .getByRole("button", { name: "Deny all" })
      .click();
    await expect(
      toast(page, `Denied ${mine} requests for web-shop.`),
    ).toBeVisible();
    await expect.poll(() => pendingCount(request, backend)).toBe(total - mine);
  });

  test("nothing waiting says so", async ({ page, backend }) => {
    await openDetail(page, backend, "data-tools");
    // data-tools has requests in this scenario; decide them all.
    const rows = page.locator("li.req");
    await expect(rows.first()).toBeVisible();
    // Wait for each row to go before the next click: a row that is still on its way out can
    // be counted but not clicked, and the click then waits for a button that never returns.
    for (let left = await rows.count(); left > 0; left -= 1) {
      await rows.first().getByRole("button", { name: /^Deny/ }).click();
      await expect(rows).toHaveCount(left - 1);
    }
    await expect(
      page.getByText("Nothing is waiting for data-tools."),
    ).toBeVisible();
    await expect(
      page.getByRole("heading", { name: "Waiting for you" }),
    ).toBeFocused();
  });
});
