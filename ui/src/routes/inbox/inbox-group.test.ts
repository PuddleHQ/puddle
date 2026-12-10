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

  it("stops at the first rule the service refuses and says how far it got", async () => {
    for (let i = 1; i <= 3; i += 1) {
      const host = `acct${i}.blob.core.windows.net`;
      inbox.add(request(i, { host }), host);
    }
    render(InboxPage);
    await fireEvent.click(
      await screen.findByRole("button", {
        name: "Deny all 3 requests for blob.core.windows.net",
      }),
    );
    const dialog = await screen.findByRole("alertdialog");
    inbox.nextDecisionStatus = 500;
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Deny all" }),
    );
    await vi.waitFor(() =>
      expect(
        toasts.items.some((t) => t.message.startsWith("Stopped after 0 of 3")),
      ).toBe(true),
    );
    expect(inbox.rules).toHaveLength(0);
    expect(toasts.items.some((t) => t.action?.label === "Undo all")).toBe(
      false,
    );
  });

  it("skips a rule whose row an earlier rule already closed, and a group that is all blocked makes nothing", async () => {
    inbox.add(request(1, { host: "a.s.example.com" }), "example.com");
    inbox.add(request(2, { host: "b.s.example.com" }), "example.com");
    inbox.add(request(3, { host: "q.y.s.example.com" }), "example.com");
    render(InboxPage);
    await fireEvent.click(
      await screen.findByRole("button", { name: /^Allow all 3 requests/ }),
    );
    const dialog = await screen.findByRole("alertdialog");
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Allow all" }),
    );
    await vi.waitFor(() =>
      expect(inbox.rules.map((r) => r.pattern)).toEqual(["*.s.example.com"]),
    );
  });

  it("says when Undo all could not take a rule back", async () => {
    shards(2);
    inbox.add(request(9, { host: "lone.other.com" }), "vsassets.io");
    render(InboxPage);
    await fireEvent.click(
      await screen.findByRole("button", { name: /^Deny all 3 requests/ }),
    );
    const dialog = await screen.findByRole("alertdialog");
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Deny all" }),
    );
    await vi.waitFor(() =>
      expect(toasts.items.some((t) => t.action?.label === "Undo all")).toBe(
        true,
      ),
    );
    const toast = toasts.items.find((t) => t.action?.label === "Undo all");
    vi.spyOn(inbox, "POST").mockResolvedValue({
      response: { status: 500, ok: false },
    } as never);
    await toast?.action?.run();
    await vi.waitFor(() =>
      expect(
        toasts.items.some((t) =>
          t.message.includes("couldn't undo 2 of 2 rules"),
        ),
      ).toBe(true),
    );
  });

  it("words a single rule and a single request in the singular, and names the request left waiting", async () => {
    inbox.add(request(1, { host: "x.example.com" }), "example.com");
    inbox.add(
      request(2, { host: "y.example.com", blocked_by: "private" }),
      "example.com",
    );
    render(InboxPage);
    await fireEvent.click(
      await screen.findByRole("button", {
        name: "Allow all 2 requests for example.com",
      }),
    );
    const dialog = await screen.findByRole("alertdialog");
    expect(dialog).toHaveTextContent("Allow 1 waiting request with 1 rule");
    expect(dialog).toHaveTextContent("1 request stays waiting");
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Allow all" }),
    );
    await vi.waitFor(() =>
      expect(toasts.items.some((t) => t.action?.label === "Undo all")).toBe(
        true,
      ),
    );
    const toast = toasts.items.find((t) => t.action?.label === "Undo all");
    expect(toast?.message).toContain("Allowed 1 request with 1 rule");
    await toast?.action?.run();
    await vi.waitFor(() =>
      expect(
        toasts.items.some((t) => t.message.startsWith("Undone: 1 rule")),
      ).toBe(true),
    );
  });

  it("says how many workspaces a group action reaches", async () => {
    inbox.add(
      request(1, { host: "x.example.com", workspace: "a" }),
      "example.com",
    );
    inbox.add(
      request(2, { host: "y.example.com", workspace: "b" }),
      "example.com",
    );
    render(InboxPage);
    await fireEvent.click(
      await screen.findByRole("button", { name: /^Deny all 2 requests/ }),
    );
    expect(await screen.findByRole("alertdialog")).toHaveTextContent(
      "for 2 workspaces",
    );
  });

  it("makes nothing for a group whose allows are all blocked", async () => {
    inbox.add(
      request(1, { host: "10.0.0.1", blocked_by: "private" }),
      "10.0.0.1",
    );
    inbox.add(
      request(2, { host: "10.0.0.2", blocked_by: "private" }),
      "10.0.0.1",
    );
    render(InboxPage);
    const allow = await screen.findByRole("button", { name: /^Allow all 2/ });
    await fireEvent.click(allow);
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("offers no group action for a group of one", async () => {
    inbox.add(request(1, { host: "a.example.com" }), "example.com");
    render(InboxPage);
    await screen.findByRole("heading", { name: "example.com" });
    expect(screen.queryByRole("button", { name: /^Allow all/ })).toBeNull();
  });
});
