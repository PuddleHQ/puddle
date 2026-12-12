// SPDX-License-Identifier: AGPL-3.0-or-later
// The confirmation before a decision that covers every workspace, and the Settings switch that
// turns it off. The rest of the decision flow is exercised through the inbox page's tests.
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = await vi.hoisted(async () => {
  const m = await import("#lib/testing/fake-inbox.ts");
  const sets = await import("#lib/testing/fake-rule-sets.ts");
  const rules = await import("#lib/testing/fake-rules.ts");
  return {
    inbox: new m.FakeInbox(),
    setsApi: new sets.FakeRuleSets(),
    rulesApi: new rules.FakeRules(),
    rule: rules.rule,
    source: new m.FakeSource(),
    request: m.request,
  };
});

vi.mock("#lib/stores/rules.svelte.ts", async (original) => {
  const mod = await original<typeof import("#lib/stores/rules.svelte.ts")>();
  return {
    ...mod,
    rulesStore: new mod.RulesStore({
      api: h.rulesApi as never,
      source: h.source,
      pollMs: 60_000,
    }),
  };
});

vi.mock("#lib/stores/rule-sets.svelte.ts", async (original) => {
  const mod =
    await original<typeof import("#lib/stores/rule-sets.svelte.ts")>();
  return {
    ...mod,
    ruleSets: new mod.RuleSetsStore({
      api: h.setsApi as never,
      source: h.source,
      pollMs: 60_000,
    }),
  };
});

vi.mock("#lib/stores/pending.svelte.ts", async (original) => {
  const mod = await original<typeof import("#lib/stores/pending.svelte.ts")>();
  return {
    ...mod,
    pending: new mod.PendingStore({
      api: h.inbox as never,
      source: h.source,
      pollMs: 60_000,
    }),
  };
});

import {
  FAKE_EFFECTIVE_LIMITS,
  FakeSettings,
} from "#lib/testing/fake-settings.ts";
import { globalSettings } from "#lib/stores/global-settings.svelte.ts";
import { pending } from "#lib/stores/pending.svelte.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";
import { mine } from "#lib/testing/fake-rule-sets.ts";
import InboxPage from "../../routes/inbox/+page.svelte";

const { inbox, setsApi, request, rulesApi, rule } = h;

beforeEach(() => {
  inbox.open = [];
  inbox.rules = [];
  inbox.calls = [];
  pending.rows = [];
  pending.decided = [];
  pending.status = "loading";
  setsApi.sets = [];
  rulesApi.calls = [];
  rulesApi.bodies = [];
  rulesApi.covers.clear();
  rulesApi.coversOfAny = [];
  globalSettings.view = null;
  for (const t of [...toasts.items]) toasts.dismiss(t.id);
});
afterEach(cleanup);

/** The settings as the API would send them, with the confirmation switch set (or left unset). */
function settingsWith(confirm: boolean | null) {
  const fake = new FakeSettings();
  fake.ui.confirm_global_rules = confirm;
  globalSettings.view = {
    effective: {} as never,
    ui: fake.ui,
    unknown_fields: [],
    revision: fake.revision(),
    vscode_server: fake.vscode,
    tools: fake.tools,
    mise_available: true,
    limits: fake.limits,
    effective_limits: FAKE_EFFECTIVE_LIMITS,
    workspace_defaults: fake.layer,
  };
}

async function chooseEveryWorkspace() {
  inbox.add(request(1, { host: "a.example.com" }), "example.com");
  render(InboxPage);
  await screen.findByRole("heading", { name: "example.com" });
  await fireEvent.click(
    screen.getByRole("button", { name: /^More choices for a\.example\.com/ }),
  );
  const dialog = await screen.findByRole("dialog", { hidden: true });
  if (dialog.parentElement) dialog.parentElement.style.visibility = "visible";
  await fireEvent.click(
    within(dialog).getByRole("radio", { name: /^Every workspace/ }),
  );
  await fireEvent.click(within(dialog).getByRole("button", { name: /Allow/ }));
}

describe("confirming a decision for every workspace", () => {
  it("asks when the switch was never set", async () => {
    settingsWith(null);
    await chooseEveryWorkspace();
    expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
    expect(inbox.rules).toHaveLength(0);
  });

  it("asks when the settings have not been read yet", async () => {
    await chooseEveryWorkspace();
    expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
  });

  it("decides at once, with the confirmation the API needs, when the switch is off", async () => {
    settingsWith(false);
    await chooseEveryWorkspace();
    await vi.waitFor(() => expect(inbox.rules).toHaveLength(1));
    expect(inbox.rules[0]?.scope).toEqual({ type: "global" });
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });
});

describe("a decision that is still being sent", () => {
  it("is sent once however often the button is pressed, and shows no error toast", async () => {
    inbox.add(request(1, { host: "a.example.com" }), "example.com");
    let release = () => {};
    inbox.gate = new Promise<void>((resolve) => (release = resolve));
    render(InboxPage);
    await screen.findByRole("heading", { name: "example.com" });
    const allow = screen.getByRole("button", {
      name: /^Allow a\.example\.com/,
    });
    await fireEvent.click(allow);
    await fireEvent.click(allow);
    release();
    await vi.waitFor(() => expect(inbox.rules).toHaveLength(1));
    inbox.gate = null;
    expect(inbox.calls.filter((c) => c.endsWith("/approve"))).toHaveLength(1);
    expect(toasts.items.filter((t) => t.tone === "error")).toHaveLength(0);
  });
});

describe("the more-choices popover", () => {
  it("closes when the more-choices button of the row it hangs from is pressed again", async () => {
    inbox.add(request(1, { host: "a.example.com" }), "example.com");
    render(InboxPage);
    await screen.findByRole("heading", { name: "example.com" });
    const more = screen.getByRole("button", {
      name: /^More choices for a\.example\.com/,
    });
    await fireEvent.click(more);
    await screen.findByRole("dialog", { hidden: true });
    await fireEvent.click(more);
    await vi.waitFor(() =>
      expect(screen.queryByRole("dialog", { hidden: true })).toBeNull(),
    );
  });
});

describe("a request that needs an exact allow", () => {
  async function optionsFor(exactOnly: boolean, suffixOffered = true) {
    setsApi.sets = [mine(4, { name: "Client X" })];
    inbox.add(
      request(1, {
        host: "a.example.com",
        exact_only: exactOnly,
        suffix_offer_accepted: suffixOffered,
      }),
      "example.com",
    );
    render(InboxPage);
    await screen.findByRole("heading", { name: "example.com" });
    await vi.waitFor(() =>
      expect(setsApi.calls).toContain("GET /api/rule-sets"),
    );
    await fireEvent.click(
      screen.getByRole("button", { name: /^More choices for a\.example\.com/ }),
    );
    const dialog = await screen.findByRole("dialog", { hidden: true });
    if (dialog.parentElement) dialog.parentElement.style.visibility = "visible";
    return dialog;
  }

  it("offers neither a subdomain choice nor a rule set", async () => {
    const dialog = await optionsFor(true);
    expect(
      within(dialog).queryByRole("radio", { name: /^Everything under/ }),
    ).toBeNull();
    expect(
      within(dialog).queryByRole("radio", { name: /Into rule set/ }),
    ).toBeNull();
    expect(
      within(dialog).getByRole("radio", { name: /^Every workspace/ }),
    ).toBeInTheDocument();
  });

  it("offers no subdomain choice when the server would refuse the suffix, but keeps the rule sets", async () => {
    const dialog = await optionsFor(false, false);
    expect(
      within(dialog).queryByRole("radio", { name: /^Everything under/ }),
    ).toBeNull();
    expect(
      within(dialog).getByRole("radio", { name: /Into rule set/ }),
    ).toBeInTheDocument();
  });

  it("offers both for an ordinary request", async () => {
    const dialog = await optionsFor(false);
    expect(
      within(dialog).getByRole("radio", { name: /^Everything under/ }),
    ).toBeInTheDocument();
    expect(
      within(dialog).getByRole("radio", { name: /Into rule set Client X/ }),
    ).toBeInTheDocument();
  });
});

describe("a wildcard decided in the inbox", () => {
  async function allowEverythingUnder() {
    inbox.add(request(1, { host: "a.example.com" }), "example.com");
    render(InboxPage);
    await screen.findByRole("heading", { name: "example.com" });
    await fireEvent.click(
      screen.getByRole("button", { name: /^More choices for a\.example\.com/ }),
    );
    const dialog = await screen.findByRole("dialog", { hidden: true });
    if (dialog.parentElement) dialog.parentElement.style.visibility = "visible";
    await fireEvent.click(
      within(dialog).getByRole("radio", { name: /^Everything under/ }),
    );
    await fireEvent.click(
      within(dialog).getByRole("button", { name: /Allow/ }),
    );
    await vi.waitFor(() => expect(inbox.rules).toHaveLength(1));
    return inbox.rules[0]!.id;
  }

  it("offers to remove the rules it makes redundant", async () => {
    const covered = rule(7, { pattern: "b.example.com" });
    rulesApi.rules = [covered];
    // Whatever id the new rule gets, it covers rule 7.
    rulesApi.coversOfAny = [{ rule: covered, cover: "redundant" }];
    await allowEverythingUnder();
    const asked = await screen.findByRole("alertdialog", {
      name: "*.example.com covers 1 rule",
    });
    await fireEvent.click(
      within(asked).getByRole("button", { name: "Remove 1 rule" }),
    );
    await vi.waitFor(() =>
      expect(rulesApi.calls).toContain("POST /api/rules/{id}/absorb"),
    );
    expect(rulesApi.bodies.at(-1)).toEqual({ ids: [7] });
    expect(rulesApi.rules).toEqual([]);
  });

  it("keeps the question open and says why when the removal fails", async () => {
    const covered = rule(7, { pattern: "b.example.com" });
    rulesApi.rules = [covered];
    rulesApi.coversOfAny = [{ rule: covered, cover: "redundant" }];
    await allowEverythingUnder();
    const asked = await screen.findByRole("alertdialog", {
      name: "*.example.com covers 1 rule",
    });
    rulesApi.down = true;
    await fireEvent.click(
      within(asked).getByRole("button", { name: "Remove 1 rule" }),
    );
    expect(await within(asked).findByRole("alert")).toHaveTextContent(
      "Puddle's service isn't answering.",
    );
    expect(rulesApi.rules).toEqual([covered]);
  });

  it("asks nothing when it covers no rule", async () => {
    await allowEverythingUnder();
    await vi.waitFor(() =>
      expect(rulesApi.calls).toContain("GET /api/rules/{id}/covers"),
    );
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });
});
