// SPDX-License-Identifier: AGPL-3.0-or-later
// Allow all N is one click on a count the user read: a request a guest sends while the dialog is
// open is not part of that count and must not be decided by the confirm.
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { tick } from "svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("#lib/stores/rule-sets.svelte.ts", async (original) =>
  (await import("../../routes/inbox/inbox-harness.ts")).ruleSetsMock(
    await original(),
  ),
);
vi.mock("#lib/stores/pending.svelte.ts", async (original) =>
  (await import("../../routes/inbox/inbox-harness.ts")).pendingMock(
    await original(),
  ),
);

import { pending } from "#lib/stores/pending.svelte.ts";
import { h } from "../../routes/inbox/inbox-harness.ts";
import WaitingRequests from "./WaitingRequests.svelte";

const { inbox, request, source } = h;

afterEach(cleanup);
afterEach(() => stop?.());
// The fake inbox is shared by every test in the file: a test that leaves requests open would
// collide with the ids the next one adds, and the store would show its stale rows until the
// first refresh answers. The store also remembers a request closed by an event,
// so this file gives each test that closes one its own ids.
afterEach(() => {
  inbox.open = [];
  pending.rows = [];
});
let stop: (() => void) | undefined;

describe("Allow all on the workspace page", () => {
  it("decides the requests the dialog showed, not one that arrived while it was open", async () => {
    inbox.add(
      request(1, { host: "a.example.com", first_seen: 2_000 }),
      "example.com",
    );
    inbox.add(
      request(2, { host: "b.example.com", first_seen: 1_000 }),
      "example.com",
    );
    stop = pending.start();
    render(WaitingRequests, {
      props: { workspace: "demo", name: "Demo" },
    } as never);
    await screen.findByRole("button", { name: "Allow all" });

    await fireEvent.click(screen.getByRole("button", { name: "Allow all" }));
    expect(await screen.findByText("Allow all 2 requests?")).toBeTruthy();

    source.emit({
      type: "pending_opened",
      request: request(9, { host: "evil.example.net", first_seen: 9_000 }),
      registrable_domain: "example.net",
    });
    await tick();

    await fireEvent.click(
      document.querySelector("[data-alert-dialog-action]") as Element,
    );
    await vi.waitFor(() =>
      expect(pending.rows.map((r) => r.request.id)).toEqual([9]),
    );
  });

  it("does not count a request answered elsewhere while the dialog is open", async () => {
    inbox.add(
      request(21, { host: "a.example.com", first_seen: 3_000 }),
      "example.com",
    );
    inbox.add(
      request(22, { host: "b.example.com", first_seen: 2_000 }),
      "example.com",
    );
    inbox.add(
      request(23, { host: "c.example.com", first_seen: 1_000 }),
      "example.com",
    );
    stop = pending.start();
    render(WaitingRequests, {
      props: { workspace: "demo", name: "Demo" },
    } as never);
    await screen.findByRole("button", { name: "Allow all" });
    await fireEvent.click(screen.getByRole("button", { name: "Allow all" }));
    expect(await screen.findByText("Allow all 3 requests?")).toBeTruthy();

    source.emit({
      type: "pending_closed",
      id: 22,
      state: "denied",
      rule_id: 9,
    });

    expect(await screen.findByText("Allow all 2 requests?")).toBeTruthy();
  });
});

describe("Allow all when a decision throws", () => {
  it("closes the dialog, counts the throw as not decided and still decides the rest", async () => {
    inbox.add(
      request(1, { host: "a.example.com", first_seen: 2_000 }),
      "example.com",
    );
    inbox.add(
      request(2, { host: "b.example.com", first_seen: 1_000 }),
      "example.com",
    );
    stop = pending.start();
    render(WaitingRequests, {
      props: { workspace: "demo", name: "Demo" },
    } as never);
    await fireEvent.click(
      await screen.findByRole("button", { name: "Allow all" }),
    );
    await screen.findByText("Allow all 2 requests?");

    const real = pending.decide.bind(pending);
    let calls = 0;
    const spy = vi
      .spyOn(pending, "decide")
      .mockImplementation(async (...args) => {
        calls += 1;
        if (calls === 1) throw new Error("network down");
        return real(...args);
      });
    await fireEvent.click(
      document.querySelector("[data-alert-dialog-action]") as Element,
    );
    await vi.waitFor(() =>
      expect(screen.queryByText("Allow all 2 requests?")).toBeNull(),
    );
    expect(spy).toHaveBeenCalledTimes(2);
    spy.mockRestore();
  });
});

describe("The duration menu on the workspace page", () => {
  it("opens the menu of how long from a row's Allow caret", async () => {
    inbox.add(
      request(41, { host: "a.example.com", first_seen: 1_000 }),
      "example.com",
    );
    stop = pending.start();
    render(WaitingRequests, {
      props: { workspace: "demo", name: "Demo" },
    } as never);
    const caret = await vi.waitFor(() => {
      const el = document.querySelector('[data-caret="allow"]');
      expect(el).toBeTruthy();
      return el as Element;
    });

    await fireEvent.click(caret);

    expect(
      await screen.findByRole("menuitem", { name: "Allow for 30 minutes" }),
    ).toBeTruthy();
  });
});
