// SPDX-License-Identifier: AGPL-3.0-or-later
import { fireEvent, screen, waitFor, within } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("#lib/stores/rule-sets.svelte.ts", async (original) =>
  (await import("./rules-harness.ts")).ruleSetsMock(await original()),
);
vi.mock("#lib/stores/request-rules.svelte.ts", async (original) =>
  (await import("./rules-harness.ts")).requestRulesMock(await original()),
);
vi.mock("#lib/stores/rules.svelte.ts", async (original) =>
  (await import("./rules-harness.ts")).rulesMock(await original()),
);

import { toasts } from "#lib/stores/toasts.svelte.ts";
import { chooseWorkspace } from "#lib/testing/choose-workspace.ts";
import { h } from "./rules-harness.ts";
import { hosts, installReset, loaded, warmUp } from "./rules-setup.ts";

const { api, rule } = h;
const shop = { type: "workspace" as const, workspace: "shop" as never };

installReset();
await warmUp();

describe("a rule that covers other rules", () => {
  beforeEach(() => {
    api.rules = [
      rule(1, { pattern: "a.example.com", scope: shop }),
      rule(2, { pattern: "c.example.com", scope: shop, effect: "deny" }),
    ];
    api.covers.clear();
  });

  async function add(host: string) {
    await loaded();
    await fireEvent.click(screen.getByRole("button", { name: "Add rule" }));
    const form = await screen.findByRole("dialog", { name: "Add a rule" });
    await fireEvent.input(within(form).getByLabelText("Host"), {
      target: { value: host },
    });
    await chooseWorkspace(within(form).getByLabelText("Workspace"), "shop");
    await fireEvent.click(
      within(form).getByRole("button", { name: "Add rule" }),
    );
  }

  it("offers to remove the ones that decide the same way and names the ones that stay", async () => {
    api.covers.set(api.nextId, [
      { rule: api.rules[0]!, cover: "redundant" },
      { rule: api.rules[1]!, cover: "stays" },
    ]);
    await add("*.example.com");
    const dialog = await screen.findByRole("alertdialog", {
      name: "*.example.com covers 2 rules",
    });
    expect(dialog).toHaveTextContent("a.example.com");
    expect(dialog).toHaveTextContent(
      "c.example.com: stays denied; it ranks above this rule.",
    );
    const remove = within(dialog).getByRole("button", {
      name: "Remove 1 rule",
    });
    await waitFor(() => expect(remove).toHaveFocus());
    await fireEvent.click(remove);
    await waitFor(() =>
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument(),
    );
    expect(api.calls).toContain("POST /api/rules/{id}/absorb");
    expect(api.bodies.at(-1)).toEqual({ ids: [1] });
    expect(toasts.items.map((t) => t.message)).toContain(
      "Removed 1 rule covered by *.example.com.",
    );
    expect(hosts()).toEqual(["*.example.com", "c.example.com"]);
  });

  it("keeps every rule when the user declines", async () => {
    api.covers.set(api.nextId, [{ rule: api.rules[0]!, cover: "redundant" }]);
    await add("*.example.com");
    const dialog = await screen.findByRole("alertdialog");
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Keep them" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument(),
    );
    expect(api.calls).not.toContain("POST /api/rules/{id}/absorb");
    expect(hosts()).toContain("a.example.com");
  });

  it("stays open on Escape while the removal is in flight", async () => {
    api.covers.set(api.nextId, [{ rule: api.rules[0]!, cover: "redundant" }]);
    await add("*.example.com");
    const dialog = await screen.findByRole("alertdialog");
    let release: () => void = () => {};
    api.hold = new Promise<void>((resolve) => {
      release = resolve;
    });
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Remove 1 rule" }),
    );
    await waitFor(() =>
      expect(api.calls).toContain("POST /api/rules/{id}/absorb"),
    );
    await fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
    release();
    api.hold = null;
    await waitFor(() =>
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument(),
    );
  });

  it("says why the removal failed, keeps the dialog open and the rules in place", async () => {
    api.covers.set(api.nextId, [{ rule: api.rules[0]!, cover: "redundant" }]);
    await add("*.example.com");
    const dialog = await screen.findByRole("alertdialog");
    api.down = true;
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Remove 1 rule" }),
    );
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Puddle's service isn't answering.",
    );
    expect(hosts()).toContain("a.example.com");
  });

  it("asks nothing when every covered rule only stays", async () => {
    api.covers.set(api.nextId, [{ rule: api.rules[1]!, cover: "stays" }]);
    await add("*.example.com");
    await waitFor(() =>
      expect(api.calls).toContain("GET /api/rules/{id}/covers"),
    );
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("names a rule of the other effect that the new rule now overrides", async () => {
    api.covers.set(api.nextId, [{ rule: api.rules[1]!, cover: "overridden" }]);
    await add("*.example.com");
    const dialog = await screen.findByRole("alertdialog");
    expect(dialog).toHaveTextContent(
      "c.example.com: was denied; this rule ranks above it, so its hosts are now allowed.",
    );
    expect(
      within(dialog).queryByRole("button", { name: /Remove/ }),
    ).not.toBeInTheDocument();
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Close" }),
    );
    expect(api.calls).not.toContain("POST /api/rules/{id}/absorb");
  });
});
