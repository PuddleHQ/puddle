// SPDX-License-Identifier: AGPL-3.0-or-later
import { fireEvent, render, screen, within } from "@testing-library/svelte";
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

import { toasts } from "#lib/stores/toasts.svelte.ts";
import InboxPage from "./+page.svelte";
import { h } from "./inbox-harness.ts";
import { installReset, warmUp } from "./inbox-setup.ts";

const { inbox, request } = h;

installReset();
await warmUp();

function shards(count: number) {
  for (let i = 1; i <= count; i += 1) {
    inbox.add(
      request(i, { host: `${i}vsblobprodcus${i}.vsblob.vsassets.io` }),
      "vsassets.io",
    );
  }
}

describe("group actions", () => {
  it("allows a burst of shards with one rule at the narrowest shared parent, after a confirm that names it", async () => {
    shards(20);
    render(InboxPage);
    const allow = await screen.findByRole("button", {
      name: "Allow all 20 requests for vsassets.io",
    });
    await fireEvent.click(allow);
    const dialog = await screen.findByRole("alertdialog");
    expect(dialog).toHaveTextContent("Allow 20 waiting requests with 1 rule");
    expect(dialog).toHaveTextContent("*.vsblob.vsassets.io (20 waiting)");
    expect(inbox.rules).toHaveLength(0);
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Allow all" }),
    );
    await vi.waitFor(() => expect(inbox.rules).toHaveLength(1));
    expect(inbox.rules[0]).toMatchObject({
      effect: "allow",
      pattern: "*.vsblob.vsassets.io",
      pattern_kind: "suffix",
    });
    await vi.waitFor(() =>
      expect(screen.queryByRole("heading", { name: "vsassets.io" })).toBeNull(),
    );
  });

  it("makes nothing when the confirm is cancelled", async () => {
    shards(3);
    render(InboxPage);
    await fireEvent.click(
      await screen.findByRole("button", { name: /^Deny all 3 requests/ }),
    );
    const dialog = await screen.findByRole("alertdialog");
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Cancel" }),
    );
    await vi.waitFor(() =>
      expect(screen.queryByRole("alertdialog")).toBeNull(),
    );
    expect(inbox.rules).toHaveLength(0);
  });

  it("denies storage accounts of one provider as exact hosts, and Undo all brings them back", async () => {
    for (let i = 1; i <= 4; i += 1) {
      const host = `acct${i}.blob.core.windows.net`;
      inbox.add(request(i, { host }), host);
    }
    render(InboxPage);
    await fireEvent.click(
      await screen.findByRole("button", {
        name: "Deny all 4 requests for blob.core.windows.net",
      }),
    );
    const dialog = await screen.findByRole("alertdialog");
    expect(dialog).toHaveTextContent("with 4 rules");
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Deny all" }),
    );
    await vi.waitFor(() => expect(inbox.rules).toHaveLength(4));
    expect(inbox.rules.every((r) => r.pattern_kind === "exact")).toBe(true);
    const toast = toasts.items.find((t) => t.action?.label === "Undo all");
    expect(toast?.message).toContain("Denied 4 requests with 4 rules");
    await toast?.action?.run();
    await vi.waitFor(() =>
      expect(
        screen.getByRole("heading", { name: "blob.core.windows.net" }),
      ).toBeInTheDocument(),
    );
    expect(screen.getAllByRole("listitem")).toHaveLength(4);
  });

  it("offers no group action for a group of one", async () => {
    inbox.add(request(1, { host: "a.example.com" }), "example.com");
    render(InboxPage);
    await screen.findByRole("heading", { name: "example.com" });
    expect(screen.queryByRole("button", { name: /^Allow all/ })).toBeNull();
  });
});
