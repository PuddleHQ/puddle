// SPDX-License-Identifier: AGPL-3.0-or-later
// The approval inbox against the real API on the fixture backend, in the browsers the
// app ships in. Every test starts from the `default` scenario (one pending request, demo ->
// registry.example.org) on its worker's own backend, so a test may decide anything it likes.
import type { APIRequestContext, Locator, Page } from "@playwright/test";
import { slowdown } from "./cpu-throttle.ts";
import { type Backend, expect, test } from "./fixture";
import {
  INBOX_SHORTCUTS,
  type InboxShortcut,
  type InboxShortcutId,
} from "../src/lib/decision/inbox-shortcuts.ts";
import {
  axeStops,
  CONVERGE_WAIT_MS,
  RECONNECT_WAIT_MS,
  watchCsp,
  staysEmpty,
  boxSide,
  staysFalse,
  hostName,
  showArrived,
  staysEqual,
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

/** A workspace asks for a host (the fixture opens a pending request, as the proxy would). */
async function ask(
  backend: Backend,
  workspace: string,
  host: string,
  more: Record<string, unknown> = {},
): Promise<void> {
  await backend.control.step({ do: "request", workspace, host, ...more });
}

const rowFor = (page: Page, host: string): Locator =>
  page.locator("li.req", {
    has: hostName(page, host),
  });

async function openInbox(page: Page, backend: Backend): Promise<void> {
  await backend.signIn(page);
  await page.goto("/inbox");
  await expect(
    page.getByRole("heading", { level: 1, name: "Inbox" }),
  ).toBeVisible();
}

async function openOptions(row: Locator, page: Page): Promise<Locator> {
  await row.getByRole("button", { name: /^More choices for/ }).click();
  const dialog = page.getByRole("dialog", { name: /^Choices for/ });
  await expect(dialog).toBeVisible();
  return dialog;
}

test.describe("the program that asked", () => {
  test("a row shows it next to the workspace, from the list and from a live request", async ({
    page,
    backend,
  }) => {
    // A workspace that is not listed reads "(deleted)", so list the one that asks.
    await backend.control.reset("inbox-workspaces");
    await ask(backend, "shop", "listed.example.com", { program: "pip" });
    await ask(backend, "shop", "plain.example.com");
    await openInbox(page, backend);
    await expect(rowFor(page, "listed.example.com")).toContainText(
      "shop (pip) · 1 try",
    );
    await expect(rowFor(page, "plain.example.com")).toContainText(
      "shop · 1 try",
    );
    await ask(backend, "shop", "live.example.com", { program: "node" });
    await expect(rowFor(page, "live.example.com")).toContainText(
      "shop (node) · 1 try",
    );
  });
});

test.describe("deciding", () => {
  test("approve here: one click, this workspace, exact host, permanent", async ({
    page,
    request,
    backend,
  }) => {
    await backend.control.reset("inbox-workspaces");
    await ask(backend, "shop", "allow.example.com");
    await openInbox(page, backend);
    const row = rowFor(page, "allow.example.com");
    await expect(row).toContainText("shop · 1 try");
    await row
      .getByRole("button", { name: "Allow allow.example.com for shop" })
      .click();
    await expect(row).toHaveCount(0);
    await expect(page.getByRole("status")).toContainText(
      "Allowed allow.example.com for workspace shop, permanently.",
    );
    const rule = (await rules(request, backend)).find(
      (r) => r.pattern === "allow.example.com",
    );
    expect(rule).toMatchObject({
      effect: "allow",
      pattern_kind: "exact",
      scope: { type: "workspace", workspace: "shop" },
      expires_at: null,
    });
    await expect(
      page.getByRole("region", { name: "Decided just now" }),
    ).toContainText("allow.example.com");
  });

  test("deny here", async ({ page, request, backend }) => {
    await ask(backend, "shop", "deny.example.com");
    await openInbox(page, backend);
    await rowFor(page, "deny.example.com")
      .getByRole("button", { name: "Deny deny.example.com for shop" })
      .click();
    await expect(rowFor(page, "deny.example.com")).toHaveCount(0);
    await expect
      .poll(async () =>
        (await rules(request, backend)).find(
          (r) => r.pattern === "deny.example.com",
        ),
      )
      .toMatchObject({
        effect: "deny",
        scope: { type: "workspace", workspace: "shop" },
      });
  });

  test("every workspace asks first; Cancel changes nothing, Confirm decides", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", "global.example.com");
    await openInbox(page, backend);
    const row = rowFor(page, "global.example.com");
    let dialog = await openOptions(row, page);
    await dialog.getByRole("radio", { name: /^Every workspace/ }).check();
    await dialog.getByRole("button", { name: "Allow", exact: true }).click();
    const confirm = page.getByRole("alertdialog", {
      name: "Allow for every workspace?",
    });
    await expect(confirm).toContainText(
      "Allow global.example.com for every workspace, permanently",
    );
    await confirm.getByRole("button", { name: "Cancel" }).click();
    await expect(confirm).toHaveCount(0);
    await expect(row).toHaveCount(1);
    await staysFalse(page, async () =>
      (await rules(request, backend)).some(
        (r) => r.pattern === "global.example.com",
      ),
    );

    dialog = await openOptions(row, page);
    await dialog.getByRole("radio", { name: /^Every workspace/ }).check();
    await dialog.getByRole("button", { name: "Allow", exact: true }).click();
    await page
      .getByRole("button", { name: "Allow in every workspace" })
      .click();
    await expect(row).toHaveCount(0);
    await expect
      .poll(async () =>
        (await rules(request, backend)).find(
          (r) => r.pattern === "global.example.com",
        ),
      )
      .toMatchObject({ effect: "allow", scope: { type: "global" } });
  });

  test("every workspace, denied, is confirmed as a deny", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", "globaldeny.example.com");
    await openInbox(page, backend);
    const dialog = await openOptions(
      rowFor(page, "globaldeny.example.com"),
      page,
    );
    await dialog.getByRole("radio", { name: /^Every workspace/ }).check();
    await dialog.getByRole("button", { name: "Deny", exact: true }).click();
    await expect(
      page.getByRole("alertdialog", { name: "Deny for every workspace?" }),
    ).toBeVisible();
    await page.getByRole("button", { name: "Deny in every workspace" }).click();
    await expect(rowFor(page, "globaldeny.example.com")).toHaveCount(0);
    await expect
      .poll(async () =>
        (await rules(request, backend)).find(
          (r) => r.pattern === "globaldeny.example.com",
        ),
      )
      .toMatchObject({ effect: "deny", scope: { type: "global" } });
  });

  test("Ctrl+click on Deny skips the chevron and asks about every workspace", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", "ctrl.example.com");
    await openInbox(page, backend);
    const row = rowFor(page, "ctrl.example.com");
    await row
      .getByRole("button", { name: /^Deny ctrl\.example\.com/ })
      .click({ modifiers: ["Control"] });
    await expect(
      page.getByRole("alertdialog", { name: "Deny for every workspace?" }),
    ).toContainText("Deny ctrl.example.com for every workspace, permanently");
    await page.getByRole("button", { name: "Deny in every workspace" }).click();
    await expect(row).toHaveCount(0);
    await expect
      .poll(async () =>
        (await rules(request, backend)).find(
          (r) => r.pattern === "ctrl.example.com",
        ),
      )
      .toMatchObject({ effect: "deny", scope: { type: "global" } });
  });

  test("a suffix rule covers the registrable domain and closes the other rows it decides", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", "a.suffix.example.com");
    await ask(backend, "shop", "b.suffix.example.com");
    await ask(backend, "docs", "c.suffix.example.com");
    await openInbox(page, backend);
    const dialog = await openOptions(
      rowFor(page, "a.suffix.example.com"),
      page,
    );
    await dialog
      .getByRole("radio", { name: /^Everything under example\.com/ })
      .check();
    await dialog.getByRole("button", { name: "Allow", exact: true }).click();
    await expect(rowFor(page, "a.suffix.example.com")).toHaveCount(0);
    await expect(rowFor(page, "b.suffix.example.com")).toHaveCount(0);
    // Another workspace's request is not covered by a rule for this one.
    await expect(rowFor(page, "c.suffix.example.com")).toHaveCount(1);
    await expect(page.getByRole("status")).toContainText(
      "also closed 1 other request",
    );
    await expect
      .poll(async () =>
        (await rules(request, backend)).find(
          (r) => r.pattern_kind === "suffix",
        ),
      )
      .toMatchObject({
        pattern: "*.example.com",
        effect: "allow",
        scope: { type: "workspace", workspace: "shop" },
      });
  });

  test("a suffix rule offers to remove the rules of the workspace it covers", async ({
    page,
    request,
    backend,
  }) => {
    // The request makes "shop" a workspace of the user, so a rule may name it.
    await ask(backend, "shop", "a.cover.example.com");
    const made = await request.post("/api/rules", {
      headers: auth(backend),
      data: {
        scope: { type: "workspace", workspace: "shop" },
        pattern: "old.example.com",
        effect: "allow",
      },
    });
    expect(made.status()).toBe(201);
    await openInbox(page, backend);
    const dialog = await openOptions(rowFor(page, "a.cover.example.com"), page);
    await dialog
      .getByRole("radio", { name: /^Everything under example\.com/ })
      .check();
    await dialog.getByRole("button", { name: "Allow", exact: true }).click();
    const asked = page.getByRole("alertdialog", {
      name: "*.example.com covers 1 rule",
    });
    await expect(asked).toContainText("old.example.com");
    await asked.getByRole("button", { name: "Remove 1 rule" }).click();
    await expect(asked).toHaveCount(0);
    await expect
      .poll(async () => (await rules(request, backend)).map((r) => r.pattern))
      .toEqual(["*.example.com"]);
  });

  test("a duration sets an expiry", async ({ page, request, backend }) => {
    await ask(backend, "shop", "duration.example.com");
    await openInbox(page, backend);
    const dialog = await openOptions(
      rowFor(page, "duration.example.com"),
      page,
    );
    await dialog
      .getByRole("combobox", { name: "How long" })
      .selectOption({ label: "1 hour" });
    await dialog.getByRole("button", { name: "Allow", exact: true }).click();
    await expect(rowFor(page, "duration.example.com")).toHaveCount(0);
    const rule = (await rules(request, backend)).find(
      (r) => r.pattern === "duration.example.com",
    );
    const now = (await backend.control.state()).now_ms;
    expect((rule?.expires_at ?? 0) - now).toBe(3_600_000);
  });

  test("undo from the toast deletes the rule and lists the request again", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", "undo.example.com");
    await openInbox(page, backend);
    await rowFor(page, "undo.example.com")
      .getByRole("button", { name: /^Allow/ })
      .click();
    await expect(rowFor(page, "undo.example.com")).toHaveCount(0);
    await expect
      .poll(async () =>
        (await rules(request, backend)).some(
          (r) => r.pattern === "undo.example.com",
        ),
      )
      .toBe(true);
    await page.getByRole("button", { name: "Undo", exact: true }).click();
    await expect(page.getByRole("status")).toContainText("Undone");
    // eslint-disable-next-line e2e/awaited-read -- waits for the write or removal the step above causes, not an absence that must hold
    await expect
      .poll(async () =>
        (await rules(request, backend)).some(
          (r) => r.pattern === "undo.example.com",
        ),
      )
      .toBe(false);
    // The request is back, and the service lists it too (a reload shows it).
    await expect(rowFor(page, "undo.example.com")).toHaveCount(1);
    await page.reload();
    await expect(rowFor(page, "undo.example.com")).toHaveCount(1);
    await expect(
      page
        .getByRole("region", { name: "Decided just now" })
        .getByText("undo.example.com"),
    ).toHaveCount(0);
  });

  test("undo from Decided just now, after the toast has gone", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", "undolist.example.com");
    await openInbox(page, backend);
    await rowFor(page, "undolist.example.com")
      .getByRole("button", { name: /^Deny/ })
      .click();
    const list = page.getByRole("region", { name: "Decided just now" });
    await expect(list).toContainText("undolist.example.com");
    // The toast lives 5 s; 15 s is three lives for a starved browser.
    await expect(
      page.getByRole("button", { name: "Undo", exact: true }),
    ).toHaveCount(0, { timeout: 15_000 * slowdown() });
    await list
      .getByRole("button", { name: /^Undo: Denied undolist\.example\.com/ })
      .click();
    // eslint-disable-next-line e2e/awaited-read -- waits for the write or removal the step above causes, not an absence that must hold
    await expect
      .poll(async () =>
        (await rules(request, backend)).some(
          (r) => r.pattern === "undolist.example.com",
        ),
      )
      .toBe(false);
  });

  test("a request decided elsewhere leaves the list at once, as the events say", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", "gone.example.com");
    await openInbox(page, backend);
    const row = rowFor(page, "gone.example.com");
    await expect(row).toHaveCount(1);
    const pending = (await (
      await request.get("/api/pending", { headers: auth(backend) })
    ).json()) as { requests: { id: number; host: string }[] };
    const id = pending.requests.find((r) => r.host === "gone.example.com")?.id;
    await request.post(`/api/pending/${id}/deny`, {
      headers: auth(backend),
      data: {},
    });
    await expect(row).toHaveCount(0, { timeout: CONVERGE_WAIT_MS });
  });

  test("a request decided elsewhere, with the stream down, is refused politely and leaves the list", async ({
    page,
    request,
    backend,
  }) => {
    await page.route("**/api/events", (route) => route.abort());
    await ask(backend, "shop", "stale.example.com");
    await openInbox(page, backend);
    const row = rowFor(page, "stale.example.com");
    await expect(row).toHaveCount(1);
    // Decided behind the page's back, as the CLI would.
    const pending = (await (
      await request.get("/api/pending", { headers: auth(backend) })
    ).json()) as { requests: { id: number; host: string }[] };
    const id = pending.requests.find((r) => r.host === "stale.example.com")?.id;
    await request.post(`/api/pending/${id}/deny`, {
      headers: auth(backend),
      data: {},
    });
    await row.getByRole("button", { name: /^Allow/ }).click();
    // The aborted stream also puts the "Live updates paused" banner up, so
    // look in the toast list only.
    await expect(
      page.getByRole("region", { name: "Notifications" }).getByRole("status"),
    ).toContainText("already decided");
    await expect(
      page.getByRole("status").filter({ hasText: "Live updates paused" }),
    ).toBeVisible();
    await expect(row).toHaveCount(0);
  });
});

test.describe("live", () => {
  test("a request that arrives while the page is open shows up, and its attempts count up", async ({
    page,
    backend,
  }) => {
    await openInbox(page, backend);
    await expect(rowFor(page, "live.example.com")).toHaveCount(0);
    await ask(backend, "shop", "live.example.com");
    await expect(rowFor(page, "live.example.com")).toBeVisible({
      timeout: CONVERGE_WAIT_MS,
    });
    await expect(page).toHaveTitle("Inbox (2) - Puddle");
    await expect(page.getByTestId("pending-badge")).toContainText("2 pending");
    await ask(backend, "shop", "live.example.com", { repeat: 2 });
    await expect(rowFor(page, "live.example.com")).toContainText("3 tries", {
      timeout: CONVERGE_WAIT_MS,
    });
  });

  test("with the event stream down, the list still converges by polling", async ({
    page,
    backend,
  }) => {
    await page.route("**/api/events", (route) => route.abort());
    await openInbox(page, backend);
    await ask(backend, "shop", "nostream.example.com");
    await showArrived(page, rowFor(page, "nostream.example.com"));
  });

  test("a restarted API makes the page resync at once", async ({
    page,
    backend,
  }) => {
    await openInbox(page, backend);
    await ask(backend, "shop", "resync.example.com");
    await backend.control.restart();
    await showArrived(
      page,
      rowFor(page, "resync.example.com"),
      RECONNECT_WAIT_MS,
    );
  });

  test("the badge and the title follow decisions at once", async ({
    page,
    backend,
  }) => {
    await ask(backend, "shop", "badge.example.com");
    await openInbox(page, backend);
    await expect(page).toHaveTitle("Inbox (2) - Puddle");
    await rowFor(page, "badge.example.com")
      .getByRole("button", { name: /^Allow/ })
      .click();
    await expect(rowFor(page, "badge.example.com")).toHaveCount(0);
    await expect(page).toHaveTitle("Inbox (1) - Puddle");
    await expect(page.getByTestId("pending-badge")).toContainText("1 pending");
  });

  test("times are relative to the clock", async ({ page, backend }) => {
    await ask(backend, "shop", "clock.example.com", { ago_ms: 5 * 60_000 });
    await ask(backend, "shop", "clock.example.com", { repeat: 1 });
    await backend.installClock(page);
    await openInbox(page, backend);
    await expect(rowFor(page, "clock.example.com")).toContainText(
      "last just now, first 5 minutes ago",
    );
  });
});

test.describe("what can't be approved, and a burst of new hosts", () => {
  test("a local destination with its toggle off names the toggle and offers only Deny", async ({
    page,
    backend,
  }) => {
    await ask(backend, "shop", "192.168.77.7");
    await openInbox(page, backend);
    const row = rowFor(page, "192.168.77.7");
    await expect(row).toContainText(
      "Private networks destinations are switched off",
    );
    await expect(
      row.getByRole("link", { name: "Private networks" }),
    ).toHaveAttribute("href", "/settings/network#local-destinations");
    await expect(row.getByRole("button", { name: /^Allow/ })).toHaveCount(0);
    await expect(row.getByRole("button", { name: /^Deny/ })).toBeVisible();
  });

  test("a burst of new hosts from one workspace is all listed, none held back", async ({
    page,
    backend,
  }) => {
    await backend.control.step({
      do: "bulk",
      workspace: "flood",
      count: 70,
      domain: "flood.example.net",
    });
    await openInbox(page, backend);
    await expect(
      page.locator("li.req", { hasText: ".flood.example.net" }),
    ).toHaveCount(70);
  });
});

test.describe("a name that looks like another", () => {
  // The proxy turns a name with letters from another script into its punycode form before anything
  // is asked or stored, so the inbox only ever receives the ASCII form: this one is Cyrillic
  // "apple.com" lookalike. The row, the button names and the rule an approval writes must all
  // carry that form, never the letters that look like the real name.
  const lookalike = "xn--80ak6aa92e.com";

  test("is listed, labelled and approved under its punycode form", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", lookalike);
    await openInbox(page, backend);
    const row = rowFor(page, lookalike);
    await expect(row).toHaveCount(1);
    const text = (await row.innerText()) + (await row.innerHTML());
    // The row's own separator is the only character outside ASCII.
    expect(
      [...text.replaceAll("\u00b7", "")].filter((c) => c.charCodeAt(0) > 0x7e),
    ).toEqual([]);
    const allow = row.getByRole("button", {
      name: `Allow ${lookalike} for shop`,
    });
    await allow.click();
    await expect(row).toHaveCount(0);
    const rule = (await rules(request, backend)).find(
      (r) => r.pattern === lookalike,
    );
    expect(rule).toMatchObject({
      effect: "allow",
      pattern_kind: "exact",
      scope: { type: "workspace", workspace: "shop" },
    });
    await staysEqual(
      page,
      async () =>
        (await rules(request, backend)).filter((r) =>
          /[^\x20-\x7e]/.test(r.pattern),
        ),
      [],
    );
  });
});

test.describe("keyboard only", () => {
  // The single keys are a Settings switch, on by default: nothing is switched on first.

  /** J or K until the row for `host` is the current one. */
  async function moveTo(page: Page, host: string): Promise<void> {
    const rows = page.locator("li.req");
    const index = (target: Locator) =>
      target.evaluate((el) =>
        [...document.querySelectorAll("li.req")].indexOf(el),
      );
    const wanted = await index(rowFor(page, host));
    const current = await index(page.locator("li.req[aria-current='true']"));
    if (wanted === current) await rows.nth(wanted).focus();
    const key = wanted >= current ? "j" : "k";
    for (let i = 0; i < Math.abs(wanted - current); i += 1) {
      await page.keyboard.press(key);
    }
    await expect(rowFor(page, host)).toHaveAttribute("aria-current", "true");
    await expect(rows.nth(wanted)).toBeFocused();
  }

  async function reach(page: Page, host: string): Promise<void> {
    await rowFor(page, host).waitFor();
    await page.locator("main").focus();
    await moveTo(page, host);
  }

  // One proof per line of the shortcuts list, pressed with the real keys in the real browsers. A
  // line without a proof does not compile; a line whose keys stop doing what it says fails here.
  const proofs: Record<
    InboxShortcutId,
    (
      s: InboxShortcut,
      at: {
        page: Page;
        request: APIRequestContext;
        backend: Backend;
        /** The three requests in the order the page lists them; the first is marked. */
        hosts: readonly [string, string, string];
      },
    ) => Promise<void>
  > = {
    allow: async (s, { page, request, backend, hosts }) => {
      await page.keyboard.press(letter(s));
      await expect(rowFor(page, hosts[0])).toHaveCount(0);
      const rule = (await rules(request, backend)).find(
        (r) => r.pattern === hosts[0],
      );
      expect(rule).toMatchObject({
        effect: "allow",
        scope: { type: "workspace", workspace: "shop" },
      });
    },
    deny: async (s, { page, request, backend, hosts }) => {
      await page.keyboard.press(letter(s));
      await expect(rowFor(page, hosts[0])).toHaveCount(0);
      const rule = (await rules(request, backend)).find(
        (r) => r.pattern === hosts[0],
      );
      expect(rule).toMatchObject({
        effect: "deny",
        scope: { type: "workspace", workspace: "shop" },
      });
    },
    allowFor: async (s, { page, request, backend, hosts }) => {
      await page.keyboard.press(s.keys.join("+"));
      await page
        .getByRole("menuitem", { name: /^Allow for 30 minutes$/ })
        .click();
      await expect(rowFor(page, hosts[0])).toHaveCount(0);
      const rule = (await rules(request, backend)).find(
        (r) => r.pattern === hosts[0],
      );
      expect(rule).toMatchObject({ effect: "allow" });
      expect(rule?.expires_at).not.toBeNull();
    },
    denyFor: async (s, { page, request, backend, hosts }) => {
      await page.keyboard.press(s.keys.join("+"));
      await page.getByRole("menuitem", { name: /^Deny for 1 day$/ }).click();
      await expect(rowFor(page, hosts[0])).toHaveCount(0);
      const rule = (await rules(request, backend)).find(
        (r) => r.pattern === hosts[0],
      );
      expect(rule).toMatchObject({ effect: "deny" });
      expect(rule?.expires_at).not.toBeNull();
    },
    next: async (s, { page, hosts }) => {
      await page.keyboard.press(letter(s));
      await expect(rowFor(page, hosts[1])).toHaveAttribute(
        "aria-current",
        "true",
      );
      await expect(rowFor(page, hosts[1])).toBeFocused();
    },
    previous: async (s, { page, hosts }) => {
      await page.keyboard.press("j");
      await page.keyboard.press("j");
      await page.keyboard.press(letter(s));
      await expect(rowFor(page, hosts[1])).toHaveAttribute(
        "aria-current",
        "true",
      );
      await expect(rowFor(page, hosts[1])).toBeFocused();
    },
    more: async (s, { page, request, backend, hosts }) => {
      const dialog = page.getByRole("dialog", { name: /^Choices for/ });
      // Focused with J ...
      await page.keyboard.press("j");
      await page.keyboard.press(s.keys[0]!);
      await expect(dialog).toHaveAccessibleName(`Choices for ${hosts[1]}`);
      await page.keyboard.press("Escape");
      await expect(dialog).toHaveCount(0);
      // ... or with a click on the request.
      await rowFor(page, hosts[2]).locator(".host").click();
      await expect(rowFor(page, hosts[2])).toBeFocused();
      await page.keyboard.press(s.keys[0]!);
      await expect(dialog).toHaveAccessibleName(`Choices for ${hosts[2]}`);
      await staysEqual(
        page,
        async () =>
          (await rules(request, backend)).filter((r) =>
            hosts.includes(r.pattern),
          ),
        [],
      );
    },
    details: async (_s, { page, hosts }) => {
      await page.keyboard.press("j");
      await page.keyboard.press("ArrowRight");
      const panel = page.getByRole("region", {
        name: `Details of the request for ${hosts[1]}`,
      });
      await expect(panel).toBeVisible();
      await page.keyboard.press("ArrowLeft");
      await expect(panel).toHaveCount(0);
    },
    everywhere: async (s, { page, request, backend, hosts }) => {
      expect(s.keys).toEqual(["Ctrl", "click"]);
      for (const [effect, host] of [
        ["Allow", hosts[0]],
        ["Deny", hosts[1]],
      ] as const) {
        await rowFor(page, host)
          .getByRole("button", { name: new RegExp(`^${effect} `) })
          .click({ modifiers: ["ControlOrMeta"] });
        const confirm = page.getByRole("alertdialog");
        await expect(confirm).toContainText(
          `${effect} ${host} for every workspace, permanently`,
        );
        await confirm
          .getByRole("button", { name: `${effect} in every workspace` })
          .click();
        await expect(rowFor(page, host)).toHaveCount(0);
      }
      const made = (await rules(request, backend))
        .filter((r) => hosts.includes(r.pattern))
        .map((r) => [r.effect, r.pattern, r.scope.type]);
      expect(made.sort()).toEqual(
        [
          ["allow", hosts[0], "global"],
          ["deny", hosts[1], "global"],
        ].sort(),
      );
    },
  };

  /** The key a single-letter line names, as Playwright presses it. */
  const letter = (s: InboxShortcut): string => {
    expect(s.singleKey).toBe(true);
    expect(s.keys).toHaveLength(1);
    return s.keys[0]!.toLowerCase();
  };

  for (const shortcut of INBOX_SHORTCUTS) {
    test(`the shortcuts list is true: ${shortcut.keys.join("+")}, ${shortcut.does}`, async ({
      page,
      request,
      backend,
    }) => {
      for (const host of [
        "s0.example.com",
        "s1.example.com",
        "s2.example.com",
      ]) {
        await ask(backend, "shop", host);
      }
      await openInbox(page, backend);
      await expect(
        page.locator("li.req .host", { hasText: /^s\d\.example\.com/ }),
      ).toHaveCount(3);
      await page.getByRole("button", { name: "Keyboard shortcuts" }).click();
      const list = page.getByRole("dialog", { name: "Keyboard shortcuts" });
      const line = list.locator(`[data-shortcut="${shortcut.id}"]`);
      await expect(line.locator("dt")).toHaveText(shortcut.keys.join("+"));
      await expect(line.locator("dd")).toHaveText(shortcut.does);
      await page.keyboard.press("Escape");
      await expect(list).toHaveCount(0);
      // The port is drawn after the name (`s0.example.com:443`); the name is what the keys act on.
      const listed = (await page.locator("li.req .host").allTextContents())
        .map((host) => host.replace(/:\d+$/, ""))
        .filter((host) => /^s\d\.example\.com$/.test(host));
      // flake-ok: the three rows were counted before the shortcuts list opened and nothing changes them
      expect(listed).toHaveLength(3);
      const hosts = listed as unknown as readonly [string, string, string];
      await reach(page, hosts[0]);
      await proofs[shortcut.id](shortcut, { page, request, backend, hosts });
    });
  }

  test("J/K move, A allows, D denies; focus lands on the next row", async ({
    page,
    request,
    backend,
  }) => {
    for (const host of ["k0.example.com", "k1.example.com", "k2.example.com"]) {
      await ask(backend, "shop", host);
    }
    await openInbox(page, backend);
    await reach(page, "k0.example.com");
    await page.keyboard.press("a");
    await expect(rowFor(page, "k0.example.com")).toHaveCount(0);
    await expect
      .poll(() =>
        page.evaluate(() => document.activeElement?.matches("li.req") ?? false),
      )
      .toBe(true);
    await moveTo(page, "k1.example.com");
    await page.keyboard.press("d");
    await expect(rowFor(page, "k1.example.com")).toHaveCount(0);
    const all = await rules(request, backend);
    expect(all.find((r) => r.pattern === "k0.example.com")?.effect).toBe(
      "allow",
    );
    expect(all.find((r) => r.pattern === "k1.example.com")?.effect).toBe(
      "deny",
    );
  });

  test("Tab reaches Allow, Deny, their duration carets and the more-choices button of a row in order; the options are a normal form that Escape closes", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", "form.example.com");
    await openInbox(page, backend);
    const row = rowFor(page, "form.example.com");
    await row.waitFor();
    await row.getByRole("button", { name: /^Allow/ }).focus();
    await page.keyboard.press("Tab");
    await expect(
      row.getByRole("button", { name: /^How long to allow/ }),
    ).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(row.getByRole("button", { name: /^Deny/ })).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(
      row.getByRole("button", { name: /^How long to deny/ }),
    ).toBeFocused();
    await page.keyboard.press("Tab");
    const chevron = row.getByRole("button", { name: /^More choices/ });
    await expect(chevron).toBeFocused();
    await page.keyboard.press("Enter");
    const dialog = page.getByRole("dialog", { name: /^Choices for/ });
    await expect(dialog).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(chevron).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(dialog).toBeVisible();
    // Opening moves focus into the form on its own, one frame after it shows. Wait for that
    // instead of pressing Tab at it: a Tab that lands before the move is swallowed by it.
    const first = dialog.getByRole("radio").first();
    await expect(first).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(
      dialog.getByRole("radio", { name: /^Only form/ }),
    ).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(first).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(chevron).toBeFocused();
    await staysFalse(page, async () =>
      (await rules(request, backend)).some(
        (r) => r.pattern === "form.example.com",
      ),
    );
  });

  test("Enter on a row opens its options; every workspace by keyboard is confirmed with Cancel focused first", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", "kglobal.example.com");
    await openInbox(page, backend);
    await reach(page, "kglobal.example.com");
    await page.keyboard.press("Enter");
    const dialog = page.getByRole("dialog", { name: /^Choices for/ });
    await expect(dialog).toBeVisible();
    await dialog.getByRole("radio", { name: /^Every workspace/ }).focus();
    await page.keyboard.press("Space");
    await dialog.getByRole("button", { name: "Allow", exact: true }).focus();
    await page.keyboard.press("Enter");
    const confirm = page.getByRole("alertdialog");
    await expect(confirm).toBeVisible();
    await expect(confirm.getByRole("button", { name: "Cancel" })).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(
      confirm.getByRole("button", { name: "Allow in every workspace" }),
    ).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(confirm).toHaveCount(0);
    await staysFalse(page, async () =>
      (await rules(request, backend)).some(
        (r) => r.pattern === "kglobal.example.com",
      ),
    );
    // The second time, confirm with the keyboard.
    await page.keyboard.press("Enter");
    const again = page.getByRole("dialog", { name: /^Choices for/ });
    await again.getByRole("radio", { name: /^Every workspace/ }).focus();
    await page.keyboard.press("Space");
    await again.getByRole("button", { name: "Allow", exact: true }).focus();
    await page.keyboard.press("Enter");
    await page.keyboard.press("Tab");
    await page.keyboard.press("Enter");
    await expect(rowFor(page, "kglobal.example.com")).toHaveCount(0);
    await expect
      .poll(
        async () =>
          (await rules(request, backend)).find(
            (r) => r.pattern === "kglobal.example.com",
          )?.scope,
      )
      .toEqual({ type: "global" });
  });

  test("a row opens its details with the Right arrow and with the chevron while live rows arrive, and no row moves", async ({
    page,
    backend,
  }) => {
    await ask(backend, "shop", "detail-a.example.com");
    await ask(backend, "shop", "detail-b.example.com");
    await openInbox(page, backend);
    await reach(page, "detail-a.example.com");
    const ids = async () =>
      page
        .locator("li.req")
        .evaluateAll((rows) =>
          rows.map((r) => (r as HTMLElement).dataset["requestId"]),
        );
    const before = await ids();
    await page.keyboard.press("ArrowRight");
    const panel = (host: string) =>
      page.getByRole("region", { name: `Details of the request for ${host}` });
    await expect(panel("detail-a.example.com")).toContainText(
      "Headers, query strings and bodies are never recorded",
    );
    // A request that arrives meanwhile does not push the open row's neighbours around.
    await ask(backend, "shop", "detail-live.example.com");
    await showArrived(page, rowFor(page, "detail-live.example.com"));
    await expect(panel("detail-a.example.com")).toBeVisible();
    await expect
      .poll(async () => (await ids()).filter((id) => before.includes(id!)))
      .toEqual(before);
    await page.keyboard.press("ArrowLeft");
    await expect(panel("detail-a.example.com")).toHaveCount(0);
    // The mouse: the chevron at the row start.
    await rowFor(page, "detail-b.example.com")
      .getByRole("button", { name: /^Show the details of/ })
      .click();
    await expect(panel("detail-b.example.com")).toBeVisible();
    await rowFor(page, "detail-b.example.com")
      .getByRole("button", { name: /^Hide the details of/ })
      .click();
    await expect(panel("detail-b.example.com")).toHaveCount(0);
  });

  test("the details list the method and path of each request, mask a token-like run, cut a long path and say why an HTTPS connection has none", async ({
    page,
    backend,
  }) => {
    const token = `ghp_${"a1b2c3d4".repeat(3)}`;
    const longPath = `/${Array.from({ length: 30 }, (_, i) => `part${i}`).join("/")}`;
    await ask(backend, "shop", "plain.example.com", {
      repeat: 2,
      request_line: { method: "GET", path: "/v1/items?token=never-kept" },
    });
    await ask(backend, "shop", "token.example.com", {
      request_line: { method: "POST", path: `/v1/keys/${token}/send` },
    });
    await ask(backend, "shop", "long.example.com", {
      request_line: { method: "PUT", path: longPath },
    });
    await ask(backend, "shop", "tls.example.com");
    await openInbox(page, backend);
    const open = async (host: string) => {
      await rowFor(page, host)
        .getByRole("button", { name: /^Show the details of/ })
        .click();
      return page.getByRole("region", {
        name: `Details of the request for ${host}`,
      });
    };

    const plain = await open("plain.example.com");
    const plainItem = plain.locator("ul.groups li");
    await expect(plainItem).toHaveCount(1);
    await expect(plainItem).toContainText("GET /v1/items");
    await expect(plainItem).toContainText("×2");
    await expect(plain).not.toContainText("never-kept");
    await expect(plain).not.toContainText("encrypted");
    await expect(plain.getByRole("button", { name: "Show full" })).toHaveCount(
      0,
    );

    const masked = await open("token.example.com");
    await expect(masked.locator("ul.groups li")).toContainText(
      "POST /v1/keys/…/send",
    );
    await expect(masked).not.toContainText(token);
    await masked.getByRole("button", { name: "Show hidden part" }).click();
    await expect(masked.locator("ul.groups li")).toContainText(
      `POST /v1/keys/${token}/send`,
    );

    const long = await open("long.example.com");
    const shown = long.locator("ul.groups li .mono");
    await expect(shown).toContainText("PUT /part0/part1");
    await expect(shown).not.toContainText("part29");
    await long.getByRole("button", { name: "Show full" }).click();
    await expect(shown).toContainText("part29");
    await expect(long.getByRole("button", { name: "Show full" })).toHaveCount(
      0,
    );

    const tls = await open("tls.example.com");
    await expect(tls.locator("ul.groups li")).toContainText(
      "HTTPS connection to tls.example.com",
    );
    await expect(tls).toContainText(
      "For a connection with no path, Puddle saw the address only",
    );
  });

  test("shortcuts do nothing while a field has focus or a dialog is open", async ({
    page,
    request,
    backend,
  }) => {
    await ask(backend, "shop", "inert.example.com");
    await openInbox(page, backend);
    await reach(page, "inert.example.com");
    const row = rowFor(page, "inert.example.com");
    await row.getByRole("button", { name: /^More choices/ }).click();
    const dialog = page.getByRole("dialog", { name: /^Choices for/ });
    await dialog.getByRole("combobox", { name: "How long" }).focus();
    await page.keyboard.press("d");
    await page.keyboard.press("a");
    await expect(row).toHaveCount(1);
    await staysFalse(page, async () =>
      (await rules(request, backend)).some(
        (r) => r.pattern === "inert.example.com",
      ),
    );
  });
});

test.describe("accessibility", () => {
  // The states are scanned at most two to a test: a scan costs seconds on a loaded host.
  const stops = axeStops([
    ["list", "options"],
    ["shortcuts"],
    ["confirm", "toast and decided list"],
    ["empty"],
  ]);
  for (const scheme of ["light", "dark"] as const) {
    for (const group of stops.groups) {
      test(`axe finds nothing in ${scheme}: ${group.join(", ")}`, async ({
        page,
        backend,
      }) => {
        const scan = stops.scanner(group);
        await ask(backend, "shop", "a.axe.example.com");
        await ask(backend, "shop", "b.axe.example.com");
        await ask(backend, "shop", "192.168.88.8");
        await page.emulateMedia({ colorScheme: scheme });
        const csp = await watchCsp(page);
        await openInbox(page, backend);
        const row = rowFor(page, "a.axe.example.com");
        await expect(row).toBeVisible();
        await scan(page, "list");

        await page.getByRole("button", { name: "Keyboard shortcuts" }).click();
        const keys = page.getByRole("dialog", { name: "Keyboard shortcuts" });
        await expect(keys).toBeVisible();
        await scan(page, "shortcuts");
        await page.keyboard.press("Escape");
        await expect(keys).toHaveCount(0);

        const dialog = await openOptions(row, page);
        await dialog.getByRole("radio", { name: /^Every workspace/ }).check();
        await scan(page, "options");

        await dialog
          .getByRole("button", { name: "Allow", exact: true })
          .click();
        await expect(page.getByRole("alertdialog")).toBeVisible();
        await scan(page, "confirm");
        // The options dialog is still leaving while the confirm is up: name the confirm's button.
        await page
          .getByRole("alertdialog")
          .getByRole("button", { name: "Cancel" })
          .click();

        await rowFor(page, "b.axe.example.com")
          .getByRole("button", { name: /^Deny/ })
          .click();
        await expect(page.getByRole("status")).toContainText("Denied");
        await scan(page, "toast and decided list");
        await staysEmpty(page, csp);

        await backend.control.reset("empty");
        await page.reload();
        await expect(
          page.getByRole("heading", { name: "All quiet" }),
        ).toBeVisible();
        await scan(page, "empty");
        scan.done();
      });
    }
  }

  test("the options leave Allow, Deny and the arrow of every row visible, not covering the rows beside them", async ({
    page,
    backend,
  }) => {
    await ask(backend, "shop", "a.axe.example.com");
    await ask(backend, "shop", "b.axe.example.com");
    await ask(backend, "shop", "c.axe.example.com");
    await openInbox(page, backend);
    const dialog = await openOptions(rowFor(page, "b.axe.example.com"), page);
    const edge = (await dialog.boundingBox())!;
    const right = edge.x + edge.width;
    const buttons = page
      .locator("li.req")
      .getByRole("button", { name: /^(Allow|Deny|More)/ });
    await expect(buttons).toHaveCount(12); // the three asked here plus the seeded rows, three buttons each
    for (const button of await buttons.all()) {
      const box = (await button.boundingBox())!;
      expect(right, "the dialog's right edge").toBeLessThanOrEqual(box.x);
    }
  });

  test("the buttons are at least 24 by 24 CSS pixels (WCAG 2.5.8)", async ({
    page,
    backend,
  }) => {
    await openInbox(page, backend);
    const row = rowFor(page, "registry.example.org");
    await expect(row).toBeVisible();
    // The expand chevron, Allow and its durations, Deny and its durations, More options.
    await expect(row.getByRole("button")).toHaveCount(6);
    const buttons = [
      ...(await row.getByRole("button").all()),
      page.getByRole("button", { name: "Keyboard shortcuts" }),
    ];
    for (const button of buttons) {
      await boxSide(button, "width").toBeGreaterThanOrEqual(24);
      await boxSide(button, "height").toBeGreaterThanOrEqual(24);
    }
  });
});
