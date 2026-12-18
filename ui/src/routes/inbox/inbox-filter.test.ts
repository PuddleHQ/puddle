// SPDX-License-Identifier: AGPL-3.0-or-later
import { fireEvent, render, screen } from "@testing-library/svelte";
import { tick } from "svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";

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

import { INBOX_FILTER_KEY } from "#lib/decision/workspace-filter.ts";
import { pending } from "#lib/stores/pending.svelte.ts";
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { workspace as fakeWorkspace } from "#lib/testing/fake-workspaces.ts";
import InboxPage from "./+page.svelte";
import { h } from "./inbox-harness.ts";
import { installReset, press, queryHostEl, warmUp } from "./inbox-setup.ts";

const { inbox, request } = h;

installReset();
await warmUp();

beforeEach(() => {
  localStorage.clear();
  workspaces.list = [fakeWorkspace("alpha"), fakeWorkspace("beta")];
});

function twoWorkspaces() {
  inbox.add(
    request(1, { host: "a1.example.com", workspace: "w-alpha", first_seen: 4 }),
    "example.com",
  );
  inbox.add(
    request(2, { host: "a2.example.com", workspace: "w-alpha", first_seen: 3 }),
    "example.com",
  );
  inbox.add(
    request(3, { host: "b1.other.org", workspace: "w-beta", first_seen: 2 }),
    "other.org",
  );
}

const chip = (name: RegExp) => screen.getByRole("button", { name });

describe("inbox workspace filter", () => {
  it("shows one chip per workspace with its count, by name, and all of them by default", async () => {
    twoWorkspaces();
    render(InboxPage);
    await screen.findByRole("heading", { name: "other.org" });
    const group = screen.getByTestId("workspace-filter");
    expect(group).toHaveTextContent("All workspaces 3");
    expect(group).toHaveTextContent("alpha 2");
    expect(group).toHaveTextContent("beta 1");
    expect(group).not.toHaveTextContent("w-alpha");
    expect(queryHostEl("a1.example.com")).not.toBeNull();
    expect(queryHostEl("b1.other.org")).not.toBeNull();
  });

  it("shows no chips while only one workspace has requests", async () => {
    inbox.add(
      request(1, { host: "a1.example.com", workspace: "w-alpha" }),
      "example.com",
    );
    render(InboxPage);
    await screen.findByRole("heading", { name: "example.com" });
    expect(screen.queryByTestId("workspace-filter")).toBeNull();
  });

  it("lists only the chosen workspace's requests, remembers the choice, and leaves the global count alone", async () => {
    twoWorkspaces();
    render(InboxPage);
    await screen.findByRole("heading", { name: "other.org" });
    await fireEvent.click(chip(/^beta/));
    expect(queryHostEl("b1.other.org")).not.toBeNull();
    expect(queryHostEl("a1.example.com")).toBeNull();
    expect(screen.queryByRole("heading", { name: "example.com" })).toBeNull();
    expect(chip(/^beta/)).toHaveAttribute("aria-pressed", "true");
    expect(localStorage.getItem(INBOX_FILTER_KEY)).toBe("w-beta");
    expect(pending.count).toBe(3);
  });

  it("starts on the remembered workspace", async () => {
    twoWorkspaces();
    localStorage.setItem(INBOX_FILTER_KEY, "w-alpha");
    render(InboxPage);
    await screen.findByRole("heading", { name: "example.com" });
    expect(queryHostEl("b1.other.org")).toBeNull();
    expect(chip(/^alpha/)).toHaveAttribute("aria-pressed", "true");
  });

  it("goes back to all workspaces and forgets the choice", async () => {
    twoWorkspaces();
    localStorage.setItem(INBOX_FILTER_KEY, "w-alpha");
    render(InboxPage);
    await screen.findByRole("heading", { name: "example.com" });
    await fireEvent.click(chip(/^All workspaces/));
    expect(queryHostEl("b1.other.org")).not.toBeNull();
    expect(localStorage.getItem(INBOX_FILTER_KEY)).toBe("");
  });

  it("moves with J and K over the filtered list only", async () => {
    twoWorkspaces();
    localStorage.setItem(INBOX_FILTER_KEY, "w-alpha");
    render(InboxPage);
    await screen.findByRole("heading", { name: "example.com" });
    const current = () =>
      document
        .querySelector("li.req[aria-current='true']")
        ?.getAttribute("data-request-id");
    expect(current()).toBe("1");
    press("j");
    await vi.waitFor(() => expect(current()).toBe("2"));
    press("j");
    press("j");
    await tick();
    expect(current()).toBe("2");
  });

  it("A allows the first row of the filtered list, not of the whole inbox", async () => {
    twoWorkspaces();
    localStorage.setItem(INBOX_FILTER_KEY, "w-beta");
    render(InboxPage);
    await screen.findByRole("heading", { name: "other.org" });
    press("a");
    await vi.waitFor(() => expect(inbox.rules).toHaveLength(1));
    expect(inbox.rules[0]).toMatchObject({ pattern: "b1.other.org" });
  });

  it("says so when the chosen workspace has nothing waiting, and offers the others", async () => {
    inbox.add(
      request(1, { host: "a1.example.com", workspace: "w-alpha" }),
      "example.com",
    );
    localStorage.setItem(INBOX_FILTER_KEY, "w-beta");
    render(InboxPage);
    const empty = await screen.findByTestId("filter-empty");
    expect(empty).toHaveTextContent("Nothing is waiting for beta");
    expect(empty).toHaveTextContent("1 request is waiting in other workspaces");
    await fireEvent.click(chip(/^All workspaces/));
    await screen.findByRole("heading", { name: "example.com" });
  });

  it("ignores a remembered workspace that no longer exists", async () => {
    twoWorkspaces();
    workspaces.status = "ready";
    localStorage.setItem(INBOX_FILTER_KEY, "w-gone");
    render(InboxPage);
    await screen.findByRole("heading", { name: "other.org" });
    expect(queryHostEl("a1.example.com")).not.toBeNull();
    expect(chip(/^All workspaces/)).toHaveAttribute("aria-pressed", "true");
  });

  it("clears the filter for a request opened from a notification that it hides", async () => {
    twoWorkspaces();
    localStorage.setItem(INBOX_FILTER_KEY, "w-alpha");
    window.history.pushState({}, "", "/inbox?request=3");
    try {
      render(InboxPage);
      await screen.findByRole("heading", { name: "other.org" });
      expect(chip(/^All workspaces/)).toHaveAttribute("aria-pressed", "true");
    } finally {
      window.history.pushState({}, "", "/");
    }
  });
});
