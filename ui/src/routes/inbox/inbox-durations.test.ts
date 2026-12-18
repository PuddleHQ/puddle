// SPDX-License-Identifier: AGPL-3.0-or-later
import { fireEvent, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";

vi.mock("$app/state", () => ({
  page: {
    get url() {
      return new URL(window.location.href);
    },
  },
}));
vi.mock("#lib/stores/rule-sets.svelte.ts", async (original) =>
  (await import("./inbox-harness.ts")).ruleSetsMock(await original()),
);
vi.mock("#lib/stores/ssh-agent-asks.svelte.ts", async (original) =>
  (await import("./inbox-harness.ts")).sshAgentAsksMock(await original()),
);
vi.mock("#lib/stores/pending.svelte.ts", async (original) =>
  (await import("./inbox-harness.ts")).pendingMock(await original()),
);

import { h } from "./inbox-harness.ts";
import {
  installReset,
  press,
  ready,
  seed,
  shortcuts,
  warmUp,
} from "./inbox-setup.ts";

const { inbox } = h;

installReset();
await warmUp();

const caret = (effect: "Allow" | "Deny", index = 0) =>
  screen.getAllByRole("button", {
    name: new RegExp(`^How long to ${effect.toLowerCase()} `),
  })[index]!;

describe("the duration menus of Allow and Deny", () => {
  it("lists 30 minutes, 1 hour, 1 day and permanently, and decides for this workspace and exact host", async () => {
    seed();
    await ready();
    await fireEvent.click(caret("Allow"));
    const items = await screen.findAllByRole("menuitem");
    expect(
      items.map((i) => i.textContent?.replace(/\s+/g, " ").trim()),
    ).toEqual([
      "Allow for 30 minutes",
      "Allow for 1 hour",
      "Allow for 1 day",
      "Allow permanently",
    ]);
    await fireEvent.click(items[1]!);
    await vi.waitFor(() =>
      expect(inbox.rules[0]).toMatchObject({
        effect: "allow",
        pattern: "a.example.com",
        pattern_kind: "exact",
        scope: { type: "workspace", workspace: "demo" },
        expires_at: 5_000_000,
      }),
    );
    const row = (
      await screen.findByRole("region", { name: "Decided just now" })
    ).querySelector("li")!;
    const text = row.textContent!.replace(/\s+/g, " ");
    expect(text).toMatch(
      /a\.example\.com for workspace demo, until [A-Z][a-z]{2} \d{1,2}, 19(69|70), \d{1,2}:\d{2}\s?[AP]M/,
    );
    expect(text).not.toContain("until in");
  });

  it("Deny's menu denies, and Permanently from the menu sets no end time", async () => {
    seed();
    await ready();
    await fireEvent.click(caret("Deny"));
    await fireEvent.click(
      await screen.findByRole("menuitem", { name: "Deny permanently" }),
    );
    await vi.waitFor(() =>
      expect(inbox.rules[0]).toMatchObject({
        effect: "deny",
        pattern: "a.example.com",
        expires_at: null,
      }),
    );
  });

  it("the caret says whether its menu is open and a second click closes it", async () => {
    seed();
    await ready();
    const first = caret("Allow");
    expect(first).toHaveAttribute("aria-expanded", "false");
    await fireEvent.click(first);
    await screen.findAllByRole("menuitem");
    expect(first).toHaveAttribute("aria-expanded", "true");
    await fireEvent.click(first);
    await vi.waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(inbox.rules).toEqual([]);
  });

  it("Escape closes the menu without deciding", async () => {
    seed();
    await ready();
    await fireEvent.click(caret("Deny", 1));
    const menu = await screen.findByRole("menu");
    await fireEvent.keyDown(menu, { key: "Escape" });
    await vi.waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(inbox.rules).toEqual([]);
  });

  it("Shift+A and Shift+D are off with the single keys", async () => {
    shortcuts(false);
    seed();
    await ready();
    await fireEvent.keyDown(document.body, { key: "A", shiftKey: true });
    await press("D");
    expect(screen.queryByRole("menu")).toBeNull();
  });
});
