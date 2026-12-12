// SPDX-License-Identifier: AGPL-3.0-or-later
// The rules screen against the real API on the fixture backend. Every test starts from the
// `lived-in` scenario (7 rules: global and per workspace, permanent and expiring) on its worker's
// own backend. The page clock is the fixture's, so relative times and expiries agree with the API.
import type { APIRequestContext, Locator, Page } from "@playwright/test";
import { type Backend, expect, test } from "./fixture";
import {
  RECONNECT_WAIT_MS,
  watchCsp,
  expectNoAxeViolations,
  staysEmpty,
  watchWrites,
  staysEqual,
  pickFromRowMenu,
  hostName,
  boxSide,
} from "./support";

interface Rule {
  id: number;
  effect: "allow" | "deny";
  pattern: string;
  pattern_kind: "exact" | "suffix";
  scope: { type: "global" } | { type: "workspace"; workspace: string };
  expires_at: number | null;
}

const auth = (backend: Backend) => ({
  Authorization: `Bearer ${backend.token}`,
});

async function rules(
  request: APIRequestContext,
  backend: Backend,
): Promise<Rule[]> {
  const response = await request.get("/api/rules", { headers: auth(backend) });
  return ((await response.json()) as { rules: Rule[] }).rules;
}

test.beforeEach(async ({ backend }) => {
  await backend.control.reset("lived-in");
});

// The page clock keeps running, and "in 3 hours" floors: on a slow machine a seeded expiry
// exactly 3 hours ahead reads "in 2 hours" a second after the page opened. A test that reads a
// seeded expiry starts the page clock this much behind the API's. (Not for a rule the page
// itself creates: it computes the expiry from its own clock, which then has to match the API's.)
const SEEDED_EXPIRY_HEAD_ROOM = 60_000;

// The toast list; the "Would this be allowed?" answer is a status too, so a bare role matches both.
const toasts = (page: Page): Locator =>
  page.getByRole("region", { name: "Notifications" }).getByRole("status");

const rowFor = (page: Page, pattern: string, workspace?: string): Locator =>
  page
    .locator("tbody tr", {
      // The pattern is drawn by `HostName`; a rule that is off has a plain "off" word beside it.
      has: hostName(page.locator("td.host"), pattern),
    })
    .filter(workspace ? { hasText: workspace } : {});

async function openRules(
  page: Page,
  backend: Backend,
  behindMs = 0,
): Promise<void> {
  await backend.installClock(page, behindMs);
  await backend.signIn(page);
  await page.goto("/rules");
  await expect(
    page.getByRole("heading", { level: 1, name: "Rules" }),
  ).toBeVisible();
  await expect(page.locator("tbody tr")).toHaveCount(7);
}

const hostsShown = (page: Page) =>
  page.locator("tbody tr td.host .mono").allTextContents();

test.describe("the list", () => {
  test("shows global and workspace rules with effect, expiry and the precedence line", async ({
    page,
    backend,
  }) => {
    await openRules(page, backend, SEEDED_EXPIRY_HEAD_ROOM);
    await expect(
      page.getByText(
        "Most specific wins: exact host over pattern, then workspace over every workspace, then deny over allow. Rule sets only fill gaps.",
      ),
    ).toBeVisible();
    const global = rowFor(page, "registry.npmjs.org");
    await expect(global).toContainText("Allow");
    await expect(global).toContainText("Every workspace");
    await expect(global).toContainText("Never");
    const suffix = rowFor(page, "*.crates.io");
    await expect(suffix).toContainText("web-shop");
    // "and subdomains" is the wildcard in the host text itself.
    await expect(suffix.locator("span.wild")).toHaveAttribute(
      "title",
      "This host and every subdomain of it",
    );
    const expiring = rowFor(page, "api.example.com");
    // The page clock starts at the fixture's now but keeps running, and the formatter truncates, so a
    // slow start reads "in 2 hours" for a rule that has 3 hours less a moment left.
    await expect(expiring).toContainText(/in [23] hours/);
    await expect(expiring.locator("time").first()).toHaveAttribute(
      "title",
      /2026/,
    );
    await expect(rowFor(page, "telemetry.example.net")).toContainText("Deny");
  });

  test("an expiry that passes shows without a reload", async ({
    page,
    backend,
  }) => {
    await openRules(page, backend, SEEDED_EXPIRY_HEAD_ROOM);
    const row = rowFor(page, "api.example.com");
    // The page clock starts at the fixture's now but keeps running, and the formatter truncates, so a
    // slow start reads "in 2 hours" for a rule that has 3 hours less a moment left.
    await expect(row).toContainText(/in [23] hours/);
    await backend.control.advance(5 * 3_600_000);
    await page.clock.fastForward(5 * 3_600_000);
    await expect(row).toHaveCount(0); // the sweeper removed it, and the next poll sees that
  });
});

test.describe("would this be allowed", () => {
  test("names the rule that decides, says asks for a host no rule covers, and changes nothing", async ({
    page,
    backend,
    request,
  }) => {
    await openRules(page, backend);
    const card = page.getByRole("region", { name: "Would this be allowed?" });
    const check = card.getByRole("button", { name: "Check" });
    await expect(check).toBeDisabled();
    await card.getByLabel("Asked from").selectOption({ label: "web-shop" });
    await card
      .getByLabel("Address")
      .fill("https://registry.npmjs.org/left-pad");
    await check.click();
    await expect(card.getByRole("status")).toHaveText(
      "Allowed: registry.npmjs.org is let through by your rule registry.npmjs.org.",
    );
    await card.getByLabel("Address").fill("telemetry.example.net:443");
    await check.click();
    await expect(card.getByRole("status")).toHaveText(
      "Denied: telemetry.example.net:443 is refused by your rule telemetry.example.net.",
    );
    await card.getByLabel("Address").fill("nothing-covers-this.example");
    await check.click();
    await expect(card.getByRole("status")).toHaveText(
      "Asks: no rule covers nothing-covers-this.example, so a request to nothing-covers-this.example would wait in the Inbox.",
    );
    await card.getByLabel("Address").fill("http://localhost:3000");
    await check.click();
    await expect(card.getByRole("status")).toContainText(
      "Blocked: localhost is",
    );
    await expect(card.getByRole("status")).toContainText("toggle is off");
    await card.getByLabel("Address").fill("https://");
    await check.click();
    await expect(card.getByRole("status")).toContainText(
      "Enter a URL or a host",
    );
    await boxSide(check, "width").toBeGreaterThanOrEqual(24);
    await boxSide(check, "height").toBeGreaterThanOrEqual(24);
    await expectNoAxeViolations(page, "the check with an answer");
    await expect
      .poll(async () => (await rules(request, backend)).length)
      .toBe(7);
  });
});

test.describe("filters and sort", () => {
  test("filter by host, workspace, effect and state; clear", async ({
    page,
    backend,
  }) => {
    await openRules(page, backend);
    await page.getByLabel("Host contains").fill("CRATES");
    await expect(page.locator("tbody tr")).toHaveCount(2);
    await expect(page.locator(".count")).toHaveText("2 of 7 rules");
    await page.getByRole("button", { name: "Clear filters" }).click();
    await expect(page.locator("tbody tr")).toHaveCount(7);

    await page
      .getByRole("search", { name: "Filter rules" })
      .getByLabel("Workspace")
      .selectOption("global");
    await expect(page.locator("tbody tr")).toHaveCount(3);
    await page
      .getByRole("search", { name: "Filter rules" })
      .getByLabel("Workspace")
      .selectOption("docs-site");
    await expect(page.locator("tbody tr")).toHaveCount(1);
    await page
      .getByRole("search", { name: "Filter rules" })
      .getByLabel("Workspace")
      .selectOption("any");
    await page.getByLabel("Effect", { exact: true }).selectOption("deny");
    await expect(page.locator("tbody tr")).toHaveCount(2);

    await page.getByLabel("Effect", { exact: true }).selectOption("any");
    await page.getByLabel("State").selectOption("expired");
    await expect(page.getByText("No rule matches")).toBeVisible();
    await page.getByRole("button", { name: "Clear filters" }).click();
    await expect(page.locator("tbody tr")).toHaveCount(7);
  });

  test("an expired rule shows as expired and the state filter finds it", async ({
    page,
    backend,
  }) => {
    await openRules(page, backend);
    // The page's clock moves on; the API's sweeper has not run yet.
    await page.clock.fastForward(5 * 3_600_000);
    await page.getByLabel("State").selectOption("expired");
    await expect(page.locator("tbody tr")).toHaveCount(1);
    await expect(rowFor(page, "api.example.com")).toContainText("Expired");
    await expect(
      rowFor(page, "api.example.com").getByRole("switch"),
    ).toHaveCount(0);
  });

  test("sorting by host is alphabetical and flips", async ({
    page,
    backend,
  }) => {
    await openRules(page, backend);
    await page.getByRole("button", { name: "Sort by host" }).click();
    const sorted = (hosts: string[]) =>
      [...hosts].sort((a, b) => a.localeCompare(b));
    await expect
      .poll(async () => {
        const shown = await hostsShown(page);
        return shown.join("\n") === sorted(shown).join("\n");
      })
      .toBe(true);
    const asc = await hostsShown(page);
    await page.getByRole("button", { name: "Sort by host" }).click();
    await expect.poll(() => hostsShown(page)).toEqual(asc.slice().reverse());
    await expect(
      page.getByRole("columnheader", { name: /host/i }),
    ).toHaveAttribute("aria-sort", "descending");
  });
});

test.describe("adding", () => {
  async function openAdd(page: Page): Promise<Locator> {
    await page.getByRole("button", { name: "Add rule" }).first().click();
    const dialog = page.getByRole("dialog", { name: "Add a rule" });
    await expect(dialog).toBeVisible();
    return dialog;
  }

  test("adds an exact deny for one workspace, with an expiry of 1 hour", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    const dialog = await openAdd(page);
    await dialog.getByLabel("Host").fill("tracker.example.org");
    await dialog.getByRole("radio", { name: "Deny" }).check();
    await dialog
      .getByLabel("Workspace", { exact: true })
      .selectOption({ label: "docs-site" });
    await dialog.getByLabel("Expires").selectOption({ label: "In 1 hour" });
    await dialog.getByRole("button", { name: "Add rule" }).click();
    await expect(dialog).toHaveCount(0);
    const row = rowFor(page, "tracker.example.org");
    await expect(row).toContainText("Deny");
    await expect(row).toContainText("docs-site");
    await expect(row).toContainText("in 1 hour");
    await expect(toasts(page)).toContainText(
      "Added: deny tracker.example.org for workspace docs-site.",
    );
    const rule = (await rules(request, backend)).find(
      (r) => r.pattern === "tracker.example.org",
    );
    expect(rule?.scope).toEqual({ type: "workspace", workspace: "docs-site" });
    const now = (await backend.control.state()).now_ms;
    expect((rule?.expires_at ?? 0) - now).toBeGreaterThanOrEqual(3_600_000);
    expect((rule?.expires_at ?? 0) - now).toBeLessThan(3_600_000 + 60_000);
  });

  test("*.suffix is stored as a suffix rule", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    const dialog = await openAdd(page);
    await dialog.getByLabel("Host").fill("*.cdn.example.org");
    await dialog
      .getByLabel("Workspace", { exact: true })
      .selectOption({ label: "web-shop" });
    await dialog.getByRole("button", { name: "Add rule" }).click();
    await expect(
      rowFor(page, "*.cdn.example.org").locator("span.wild"),
    ).toHaveAttribute("title", "This host and every subdomain of it");
    const rule = (await rules(request, backend)).find(
      (r) => r.pattern === "*.cdn.example.org",
    );
    expect(rule?.pattern_kind).toBe("suffix");
  });

  test("a public suffix is refused by the server and shown at the field", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    const before = (await rules(request, backend)).length;
    const dialog = await openAdd(page);
    await dialog.getByLabel("Host").fill("*.com");
    await dialog
      .getByLabel("Workspace", { exact: true })
      .selectOption({ label: "web-shop" });
    await dialog.getByRole("button", { name: "Add rule" }).click();
    const error = dialog.getByRole("alert");
    await expect(error).toContainText(/public suffix/i);
    await expect(dialog.getByLabel("Host")).toHaveAttribute(
      "aria-invalid",
      "true",
    );
    await expect(dialog.getByLabel("Host")).toHaveValue("*.com");
    await staysEqual(
      page,
      async () => (await rules(request, backend)).length,
      before,
    );
    // Correcting it works.
    await dialog.getByLabel("Host").fill("*.example.com");
    await dialog.getByRole("button", { name: "Add rule" }).click();
    await expect(dialog).toHaveCount(0);
    await expect
      .poll(async () => (await rules(request, backend)).length)
      .toBe(before + 1);
  });

  test("a provider's shared suffix needs one workspace and a confirmation", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    const before = (await rules(request, backend)).length;
    const dialog = await openAdd(page);
    await dialog.getByLabel("Host").fill("*.blob.core.windows.net");
    await dialog
      .getByLabel("Workspace", { exact: true })
      .selectOption({ label: "web-shop" });
    await dialog.getByRole("button", { name: "Add rule" }).click();
    const confirm = page.getByRole("alertdialog", {
      name: "Cover every account of this provider?",
    });
    await expect(confirm).toContainText("*.blob.core.windows.net");
    await expect(confirm).toContainText("other people's accounts");
    await staysEqual(
      page,
      async () => (await rules(request, backend)).length,
      before,
    );
    await confirm.getByRole("button", { name: "Cancel" }).click();
    await expect(dialog.getByLabel("Host")).toHaveValue(
      "*.blob.core.windows.net",
    );
    await dialog.getByRole("button", { name: "Add rule" }).click();
    await page
      .getByRole("alertdialog")
      .getByRole("button", { name: "Allow every account" })
      .click();
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
    await expect(rowFor(page, "*.blob.core.windows.net")).toContainText(
      "web-shop",
    );
    const rule = (await rules(request, backend)).find(
      (r) => r.pattern === "*.blob.core.windows.net",
    );
    expect(rule?.pattern_kind).toBe("suffix");
    expect(rule?.scope).toEqual({ type: "workspace", workspace: "web-shop" });
  });

  test("a broad suffix stays refused even for one workspace", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    const before = (await rules(request, backend)).length;
    for (const host of ["*.amazonaws.com", "*.windows.net"]) {
      const dialog = page.getByRole("dialog", { name: "Add a rule" });
      if (!(await dialog.isVisible())) await openAdd(page);
      await dialog.getByLabel("Host").fill(host);
      await dialog
        .getByLabel("Workspace", { exact: true })
        .selectOption({ label: "web-shop" });
      await dialog.getByRole("button", { name: "Add rule" }).click();
      await expect(dialog.getByRole("alert")).toContainText(
        "anyone can register",
      );
    }
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
    await staysEqual(
      page,
      async () => (await rules(request, backend)).length,
      before,
    );
  });

  test("a bad host is refused inline; empty fields never reach the server", async ({
    page,
    backend,
  }) => {
    await openRules(page, backend);
    const dialog = await openAdd(page);
    const writes = watchWrites(page, /^\/api\/rules(\/|$)/);
    await dialog.getByRole("button", { name: "Add rule" }).click();
    await expect(dialog.getByRole("alert")).toHaveCount(2);
    await staysEmpty(page, async () => writes());
    await dialog.getByLabel("Host").fill("not a host");
    await dialog
      .getByLabel("Workspace", { exact: true })
      .selectOption({ label: "web-shop" });
    await dialog.getByRole("button", { name: "Add rule" }).click();
    await expect(dialog.getByRole("alert")).toHaveCount(1);
    await expect(dialog).toBeVisible();
    // The server refuses a host the form cannot judge; that one request is the only write.
    await staysEqual(page, async () => writes(), ["POST /api/rules"]);
  });

  test("a rule for every workspace asks first; Cancel returns to the form", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    const before = (await rules(request, backend)).length;
    const dialog = await openAdd(page);
    await dialog.getByLabel("Host").fill("everywhere.example.org");
    await dialog.getByRole("radio", { name: /^Every workspace/ }).check();
    await dialog.getByRole("button", { name: "Add rule" }).click();
    const confirm = page.getByRole("alertdialog", {
      name: "Allow for every workspace?",
    });
    await expect(confirm).toContainText("everywhere.example.org");
    await staysEqual(
      page,
      async () => (await rules(request, backend)).length,
      before,
    );
    await confirm.getByRole("button", { name: "Cancel" }).click();
    await expect(dialog).toBeVisible();
    await expect(dialog.getByLabel("Host")).toHaveValue(
      "everywhere.example.org",
    );
    await dialog.getByRole("button", { name: "Add rule" }).click();
    await page
      .getByRole("alertdialog")
      .getByRole("button", { name: "Allow in every workspace" })
      .click();
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
    await expect(rowFor(page, "everywhere.example.org")).toContainText(
      "Every workspace",
    );
    await expect
      .poll(async () => (await rules(request, backend)).length)
      .toBe(before + 1);
  });

  test("a new rule that decides a pending request closes it and the badge follows", async ({
    page,
    backend,
  }) => {
    await backend.control.step({
      do: "request",
      workspace: "web-shop",
      host: "closes.example.org",
    });
    await openRules(page, backend);
    const badge = page.getByTestId("pending-badge");
    await expect(badge).toBeVisible();
    const count = Number(
      ((await badge.textContent()) ?? "").trim().split(/\s/)[0],
    );
    const dialog = await openAdd(page);
    await dialog.getByLabel("Host").fill("closes.example.org");
    await dialog
      .getByLabel("Workspace", { exact: true })
      .selectOption({ label: "web-shop" });
    await dialog.getByRole("button", { name: "Add rule" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(async () => {
      const text = (await badge.textContent()) ?? "";
      expect(Number(text.trim().split(/\s/)[0])).toBe(count - 1);
    }).toPass();
  });
});

test.describe("a wildcard that covers other rules", () => {
  async function addViaApi(
    request: APIRequestContext,
    backend: Backend,
    pattern: string,
    effect: "allow" | "deny",
  ): Promise<number> {
    const response = await request.post("/api/rules", {
      headers: auth(backend),
      data: {
        scope: { type: "workspace", workspace: "web-shop" },
        pattern,
        effect,
      },
    });
    expect(response.status()).toBe(201);
    return ((await response.json()) as Rule).id;
  }

  test("adding one offers to remove the rules that decide the same way; a deny stays", async ({
    page,
    request,
    backend,
  }) => {
    // lived-in holds api.example.com (allow, web-shop).
    await openRules(page, backend);
    await addViaApi(request, backend, "cdn.a.example.com", "allow");
    await addViaApi(request, backend, "tracker.example.com", "deny");
    await expect(rowFor(page, "tracker.example.com")).toHaveCount(1);
    await page.getByRole("button", { name: "Add rule" }).first().click();
    const form = page.getByRole("dialog", { name: "Add a rule" });
    await form.getByLabel("Host").fill("*.example.com");
    await form
      .getByLabel("Workspace", { exact: true })
      .selectOption({ label: "web-shop" });
    await form.getByRole("button", { name: "Add rule" }).click();
    const asked = page.getByRole("alertdialog", {
      name: "*.example.com covers 3 rules",
    });
    await expect(asked).toBeVisible();
    await expect(asked).toContainText("api.example.com");
    await expect(asked).toContainText("cdn.a.example.com");
    await expect(asked).toContainText(
      "tracker.example.com: stays denied; it ranks above this rule.",
    );
    await expectNoAxeViolations(page, "covered rules");
    await asked.getByRole("button", { name: "Remove 2 rules" }).click();
    await expect(asked).toHaveCount(0);
    await expect(toasts(page)).toContainText(
      "Removed 2 rules covered by *.example.com.",
    );
    await expect(rowFor(page, "api.example.com")).toHaveCount(0);
    await expect(rowFor(page, "cdn.a.example.com")).toHaveCount(0);
    await expect(rowFor(page, "tracker.example.com")).toHaveCount(1);
    const mine = new Set([
      "api.example.com",
      "cdn.a.example.com",
      "tracker.example.com",
      "*.example.com",
    ]);
    const left = (await rules(request, backend))
      .map((r) => r.pattern)
      .filter((p) => mine.has(p))
      .sort();
    expect(left).toEqual(["*.example.com", "tracker.example.com"]);
  });

  test("an edit into a wildcard asks too, and Keep them keeps every rule", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    await addViaApi(request, backend, "x.example.org", "allow");
    await addViaApi(request, backend, "*.y.example.org", "allow");
    await expect(rowFor(page, "*.y.example.org")).toHaveCount(1);
    await pickFromRowMenu(rowFor(page, "x.example.org"), /^Edit rule/);
    const form = page.getByRole("dialog", { name: "Edit rule" });
    await form.getByLabel("Host").fill("*.example.org");
    await form.getByRole("button", { name: "Save rule" }).click();
    const asked = page.getByRole("alertdialog", {
      name: "*.example.org covers 1 rule",
    });
    await expect(asked).toContainText("*.y.example.org");
    await asked.getByRole("button", { name: "Keep them" }).click();
    await expect(asked).toHaveCount(0);
    await expect(rowFor(page, "*.y.example.org")).toHaveCount(1);
    await expect
      .poll(async () =>
        (await rules(request, backend)).some(
          (r) => r.pattern === "*.y.example.org",
        ),
      )
      .toBe(true);
  });
});

test.describe("editing a rule in place", () => {
  async function addRule(page: Page, host: string): Promise<Locator> {
    await page.getByRole("button", { name: "Add rule" }).first().click();
    const dialog = page.getByRole("dialog", { name: "Add a rule" });
    await dialog.getByLabel("Host").fill(host);
    await dialog.getByRole("radio", { name: "Deny" }).check();
    await dialog
      .getByLabel("Workspace", { exact: true })
      .selectOption({ label: "web-shop" });
    await dialog.getByRole("button", { name: "Add rule" }).click();
    await expect(dialog).toHaveCount(0);
    return rowFor(page, host);
  }

  test("changes the same rule, and closes the waiting request it now decides", async ({
    page,
    request,
    backend,
  }) => {
    await backend.control.step({
      do: "request",
      workspace: "web-shop",
      host: "waiting.example.org",
    });
    await openRules(page, backend);
    const badge = page.getByTestId("pending-badge");
    await expect(badge).toBeVisible();
    const count = Number(
      ((await badge.textContent()) ?? "").trim().split(/\s/)[0],
    );
    const before = await addRule(page, "edit-me.example.org");
    await expect(before).toBeVisible();
    const id = (await rules(request, backend)).find(
      (r) => r.pattern === "edit-me.example.org",
    )?.id;
    await pickFromRowMenu(before, /^Edit rule/);
    const dialog = page.getByRole("dialog", { name: "Edit rule" });
    await expect(dialog.getByLabel("Host")).toHaveValue("edit-me.example.org");
    await expect(dialog.getByRole("radio", { name: "Deny" })).toBeChecked();
    await dialog.getByLabel("Host").fill("waiting.example.org");
    await dialog.getByRole("button", { name: "Save rule" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(toasts(page)).toContainText(
      "Saved: deny waiting.example.org for workspace web-shop.",
    );
    await expect(rowFor(page, "waiting.example.org")).toBeVisible();
    await expect(rowFor(page, "edit-me.example.org")).toHaveCount(0);
    const after = (await rules(request, backend)).filter(
      (r) => r.pattern === "waiting.example.org",
    );
    expect(after.map((r) => r.id)).toEqual([id]);
    await expect(async () => {
      const text = (await badge.textContent()) ?? "";
      expect(Number(text.trim().split(/\s/)[0])).toBe(count - 1);
    }).toPass();
  });

  test("a public suffix is refused at the host field and the rule stays as it was", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    const row = await addRule(page, "stays.example.org");
    await pickFromRowMenu(row, /^Edit rule/);
    const dialog = page.getByRole("dialog", { name: "Edit rule" });
    await dialog.getByLabel("Host").fill("*.com");
    await dialog.getByRole("button", { name: "Save rule" }).click();
    await expect(dialog.getByRole("alert")).toContainText(/public suffix/i);
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await expect(rowFor(page, "stays.example.org")).toBeVisible();
    await expect
      .poll(async () =>
        (await rules(request, backend)).some(
          (r) => r.pattern === "stays.example.org",
        ),
      )
      .toBe(true);
  });
});

test.describe("changing the expiry", () => {
  test("makes an expiring rule permanent, and a permanent rule expire", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    const expiring = rowFor(page, "api.example.com");
    await pickFromRowMenu(
      expiring,
      /^Change expiry\s*:\s*allow api\.example\.com/,
    );
    const dialog = page.getByRole("dialog", { name: "Change expiry" });
    await expect(dialog).toContainText("api.example.com");
    await dialog.getByRole("button", { name: "Save" }).click();
    await expect(dialog.getByRole("alert")).toContainText(/choose when/i);
    await dialog
      .getByLabel("Ends")
      .selectOption({ label: "Never (permanent)" });
    await dialog.getByRole("button", { name: "Save" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(expiring).toContainText("Never");
    await expect
      .poll(
        async () =>
          (await rules(request, backend)).find(
            (r) => r.pattern === "api.example.com",
          )?.expires_at,
      )
      .toBeNull();

    const permanent = rowFor(page, "registry.npmjs.org");
    await pickFromRowMenu(permanent, /^Change expiry/);
    await dialog.getByLabel("Ends").selectOption({ label: "In 8 hours" });
    await dialog.getByRole("button", { name: "Save" }).click();
    await expect(permanent).toContainText("in 8 hours");
    const now = (await backend.control.state()).now_ms;
    const changed = (await rules(request, backend)).find(
      (r) => r.pattern === "registry.npmjs.org",
    );
    expect((changed?.expires_at ?? 0) - now).toBeGreaterThanOrEqual(28_800_000);
    expect((changed?.expires_at ?? 0) - now).toBeLessThan(28_800_000 + 60_000);
  });

  test("a rule deleted elsewhere is reported and leaves the list", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    const target = (await rules(request, backend)).find(
      (r) => r.pattern === "api.example.com",
    );
    await pickFromRowMenu(rowFor(page, "api.example.com"), /^Change expiry/);
    await request.delete(`/api/rules/${target?.id}`, {
      headers: auth(backend),
    });
    const dialog = page.getByRole("dialog", { name: "Change expiry" });
    await dialog.getByLabel("Ends").selectOption({ label: "In 1 day" });
    await dialog.getByRole("button", { name: "Save" }).click();
    await expect(dialog.getByRole("alert")).toContainText("already gone");
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await expect(rowFor(page, "api.example.com")).toHaveCount(0);
  });
});

test.describe("deleting", () => {
  test("asks, names the rule, and deletes on confirm; Cancel keeps it", async ({
    page,
    request,
    backend,
  }) => {
    await openRules(page, backend);
    const row = rowFor(page, "telemetry.example.net");
    await pickFromRowMenu(row, /^Delete rule/);
    const confirm = page.getByRole("alertdialog", {
      name: "Delete this rule?",
    });
    await expect(confirm).toContainText(
      "deny telemetry.example.net for every workspace",
    );
    await expect(confirm.getByRole("button", { name: "Cancel" })).toBeFocused();
    await confirm.getByRole("button", { name: "Cancel" }).click();
    await expect(row).toBeVisible();

    await pickFromRowMenu(row, /^Delete rule/);
    await confirm.getByRole("button", { name: "Delete rule" }).click();
    await expect(confirm).toHaveCount(0);
    await expect(row).toHaveCount(0);
    await expect(toasts(page)).toContainText(
      "Deleted: deny telemetry.example.net",
    );
    // eslint-disable-next-line e2e/awaited-read -- waits for the write or removal the step above causes, not an absence that must hold
    await expect
      .poll(async () =>
        (await rules(request, backend)).some(
          (r) => r.pattern === "telemetry.example.net",
        ),
      )
      .toBe(false);
    // Focus did not fall to the page.
    await expect(page.locator("body")).not.toBeFocused();
    await expect
      .poll(() =>
        page.evaluate(() => document.activeElement?.closest("tr") !== null),
      )
      .toBe(true);
  });

  test("the last rule going leaves the empty state and focus on the heading", async ({
    page,
    backend,
  }) => {
    await backend.control.reset("default");
    await backend.control.step({
      do: "rule",
      effect: "allow",
      pattern: "only.example.org",
    });
    await backend.installClock(page);
    await backend.signIn(page);
    await page.goto("/rules");
    await pickFromRowMenu(page.locator("tbody tr"), /^Delete rule/);
    await page
      .getByRole("alertdialog")
      .getByRole("button", { name: "Delete rule" })
      .click();
    await expect(
      page.getByRole("heading", { name: "No rules yet" }),
    ).toBeVisible();
    await expect(
      page.getByRole("heading", { level: 1, name: "Rules" }),
    ).toBeFocused();
  });
});

test.describe("staying current", () => {
  test("a rule changed from outside appears without a reload (refetch fallback)", async ({
    page,
    backend,
  }) => {
    await openRules(page, backend);
    await backend.control.step({
      do: "rule",
      effect: "deny",
      pattern: "elsewhere.example.org",
    });
    await page.clock.fastForward(11_000);
    await expect(rowFor(page, "elsewhere.example.org")).toBeVisible();
    await expect(page.locator("tbody tr")).toHaveCount(8);
  });

  test("a rule added or expired behind the page's back shows at once, by event", async ({
    page,
    backend,
  }) => {
    await openRules(page, backend);
    // No clock movement: only the event stream can make this appear before the 10 s poll. The 4 s
    // waits below stay unscaled on purpose: a bound at or above the poll interval would pass by
    // polling and stop proving the event path. On starved WebKit (2 CPUs, 8 busy loops) 48 of 48 pass.
    await backend.control.step({
      do: "rule",
      effect: "allow",
      pattern: "by-event.example.org",
    });
    await expect(rowFor(page, "by-event.example.org")).toBeVisible({
      timeout: 4000,
    });
    await backend.control.advance(5 * 3_600_000);
    await expect(rowFor(page, "api.example.com")).toHaveCount(0, {
      timeout: 4000,
    });
  });

  test("a restarted API is picked up again", async ({ page, backend }) => {
    await openRules(page, backend);
    await backend.control.restart();
    await backend.control.step({
      do: "rule",
      effect: "allow",
      pattern: "after-restart.example.org",
    });
    await expect(rowFor(page, "after-restart.example.org")).toBeVisible({
      timeout: RECONNECT_WAIT_MS,
    });
  });
});

test.describe("keyboard only", () => {
  test("add, change expiry and delete without a pointer", async ({
    page,
    backend,
  }) => {
    await openRules(page, backend);
    await page.getByRole("button", { name: "Add rule" }).first().focus();
    await page.keyboard.press("Enter");
    const dialog = page.getByRole("dialog", { name: "Add a rule" });
    await expect(dialog.getByLabel("Host")).toBeFocused();
    await page.keyboard.type("keys.example.org");
    await page.keyboard.press("Tab"); // the checked radio of the group (Allow)
    await page.keyboard.press("ArrowRight"); // Deny
    await expect(dialog.getByRole("radio", { name: "Deny" })).toBeChecked();
    // The workspace field offers the known workspaces as a datalist. When the typed name matches
    // a suggestion, WebKit's Enter accepts that suggestion instead of submitting, so submit from the
    // button, which is the same keyboard path and does not depend on the suggestion popup.
    await dialog
      .getByLabel("Workspace", { exact: true })
      .selectOption({ label: "web-shop" });
    await dialog.getByRole("button", { name: "Add rule" }).focus();
    await page.keyboard.press("Enter");
    await expect(dialog).toHaveCount(0);
    const row = rowFor(page, "keys.example.org");
    await expect(row).toContainText("Deny");
    // Focus returns somewhere sensible, not to the page.
    await expect(
      page.getByRole("button", { name: "Add rule" }).first(),
    ).toBeFocused();

    const trigger = row.getByRole("button", { name: /^More about/ });
    await trigger.focus();
    await page.keyboard.press("Enter");
    await page.getByRole("menuitem", { name: /^Change expiry/ }).click();
    const expiry = page.getByRole("dialog", { name: "Change expiry" });
    await expect(expiry.getByLabel("Ends")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(expiry).toHaveCount(0);
    await expect(trigger).toBeFocused();

    await page.keyboard.press("Enter");
    await page.getByRole("menuitem", { name: /^Delete rule/ }).click();
    const confirm = page.getByRole("alertdialog");
    await expect(confirm.getByRole("button", { name: "Cancel" })).toBeFocused();
    await page.keyboard.press("Tab");
    await page.keyboard.press("Enter");
    await expect(row).toHaveCount(0);
  });
});

test.describe("accessibility", () => {
  // A scan costs 3 to 4 s in WebKit on a loaded host, and the six of the whole walk in one test
  // went past its 30 s limit: a few stops per test, so none is near it.
  for (const scheme of ["light", "dark"] as const) {
    test(`axe finds nothing in ${scheme}: the list and the add dialog with errors`, async ({
      page,
      backend,
    }) => {
      await page.emulateMedia({ colorScheme: scheme });
      const csp = await watchCsp(page);
      await openRules(page, backend);
      await expectNoAxeViolations(page, "list");

      await page.getByRole("button", { name: "Add rule" }).first().click();
      const add = page.getByRole("dialog", { name: "Add a rule" });
      await add.getByRole("button", { name: "Add rule" }).click();
      await expect(add.getByRole("alert")).toHaveCount(2);
      await expectNoAxeViolations(page, "add with errors");
      await staysEmpty(page, csp);
    });

    test(`axe finds nothing in ${scheme}: the expiry and delete dialogs and the toast`, async ({
      page,
      backend,
    }) => {
      await page.emulateMedia({ colorScheme: scheme });
      const csp = await watchCsp(page);
      await openRules(page, backend);
      await pickFromRowMenu(rowFor(page, "api.example.com"), /^Change expiry/);
      await expectNoAxeViolations(page, "expiry");
      await page.keyboard.press("Escape");

      await pickFromRowMenu(rowFor(page, "api.example.com"), /^Delete rule/);
      await expectNoAxeViolations(page, "delete");
      await page
        .getByRole("button", { name: "Delete rule", exact: true })
        .click();
      await expect(toasts(page)).toContainText("Deleted");
      await expectNoAxeViolations(page, "toast");
      await staysEmpty(page, csp);
    });

    test(`axe finds nothing in ${scheme}: the empty state`, async ({
      page,
      backend,
    }) => {
      await page.emulateMedia({ colorScheme: scheme });
      const csp = await watchCsp(page);
      await backend.control.reset("empty");
      await backend.installClock(page);
      await backend.signIn(page);
      await page.goto("/rules");
      await expect(
        page.getByRole("heading", { name: "No rules yet" }),
      ).toBeVisible();
      await expectNoAxeViolations(page, "empty");
      await staysEmpty(page, csp);
    });
  }

  test("the buttons are at least 24 by 24 CSS pixels (WCAG 2.5.8)", async ({
    page,
    backend,
  }) => {
    await openRules(page, backend);
    // One "..." menu button per row since the row menu replaced Edit, Change expiry and Delete.
    const buttons = await page
      .locator("tbody tr")
      .first()
      .getByRole("button")
      .all();
    // eslint-disable-next-line e2e/awaited-read -- the buttons are listed after the heading asserted above, a snapshot of settled markup
    expect(buttons).toHaveLength(1);
    for (const button of [
      ...buttons,
      ...(await page.getByRole("button", { name: /^Sort by/ }).all()),
    ]) {
      const box = await button.boundingBox();
      expect(box?.width ?? 0).toBeGreaterThanOrEqual(24);
      expect(box?.height ?? 0).toBeGreaterThanOrEqual(24);
    }
  });
});
