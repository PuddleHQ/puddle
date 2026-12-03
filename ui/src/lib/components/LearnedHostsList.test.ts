// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = await vi.hoisted(async () => {
  const mod = await import("#lib/testing/fake-learned.ts");
  return new mod.FakeLearnedApi();
});
vi.mock("#lib/api/client.ts", () => ({ api }));

import { learned } from "#lib/testing/fake-learned.ts";
import { announceLearnedChange } from "#lib/interception/learned.ts";
import LearnedHostsList from "./LearnedHostsList.svelte";

beforeEach(() => {
  api.hosts = [];
  api.calls = [];
  api.bodies = [];
  api.down = false;
  api.refuse = null;
});
afterEach(cleanup);

const show = () => render(LearnedHostsList, { id: "w-web" });

describe("the hosts a tool refused Puddle's certificate for", () => {
  it("explains an empty list", async () => {
    show();
    expect(
      await screen.findByText(/^None\. A host appears here/),
    ).toBeInTheDocument();
    expect(screen.queryByRole("list")).toBeNull();
  });

  it("says how often, when and whether each host is left alone", async () => {
    api.hosts = [
      learned("api.once.test", {
        count: 1,
        passed_through: true,
        expires_in_secs: 3 * 3600 + 120,
      }),
      learned("old.many.test", { count: 4 }),
    ];
    show();
    const once = (await screen.findByText("api.once.test")).closest("li")!;
    expect(once).toHaveTextContent("refused once");
    expect(once).toHaveTextContent("first 2 hours ago");
    expect(once).toHaveTextContent("last 1 minute ago");
    expect(once).toHaveTextContent(
      "left alone, decrypted again by itself in 3 hours 2 minutes",
    );
    const many = screen.getByText("old.many.test").closest("li")!;
    expect(many).toHaveTextContent("refused 4 times");
    expect(many).toHaveTextContent(/; decrypted Make permanent here/);
  });

  it("offers Try decrypting again only for a host that is left alone", async () => {
    api.hosts = [
      learned("left.test", { passed_through: true, expires_in_secs: 600 }),
      learned("decrypted.test"),
    ];
    show();
    await screen.findByText("left.test");
    expect(
      screen.getByRole("button", { name: "Try decrypting left.test again" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", {
        name: "Try decrypting decrypted.test again",
      }),
    ).toBeNull();
  });

  it("decrypts a host again and shows it as decrypted afterwards", async () => {
    api.hosts = [
      learned("left.test", { passed_through: true, expires_in_secs: 600 }),
    ];
    show();
    await fireEvent.click(
      await screen.findByRole("button", {
        name: "Try decrypting left.test again",
      }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("button", {
          name: "Try decrypting left.test again",
        }),
      ).toBeNull(),
    );
    expect(screen.getByText("left.test").closest("li")).toHaveTextContent(
      /; decrypted Make permanent here/,
    );
  });

  it("decrypts every host again from one button, shown only while one is left alone", async () => {
    api.hosts = [
      learned("a.test", { passed_through: true, expires_in_secs: 60 }),
      learned("b.test", { passed_through: true, expires_in_secs: 60 }),
    ];
    show();
    await fireEvent.click(
      await screen.findByRole("button", { name: "Try decrypting all again" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Try decrypting all again" }),
      ).toBeNull(),
    );
    expect(api.calls).toContain(
      "DELETE /api/workspaces/{id}/interception/learned",
    );
  });

  it("makes a host permanent for this workspace and drops it from the list", async () => {
    api.hosts = [learned("keep.test"), learned("gone.test")];
    show();
    await fireEvent.click(
      await screen.findByRole("button", {
        name: "Never decrypt gone.test in this workspace",
      }),
    );
    await waitFor(() => expect(screen.queryByText("gone.test")).toBeNull());
    expect(screen.getByText("keep.test")).toBeInTheDocument();
    expect(api.bodies).toContainEqual({ scope: "workspace" });
  });

  it("makes a host permanent everywhere", async () => {
    api.hosts = [learned("gone.test")];
    show();
    await fireEvent.click(
      await screen.findByRole("button", {
        name: "Never decrypt gone.test in any workspace",
      }),
    );
    await waitFor(() => expect(screen.queryByText("gone.test")).toBeNull());
    expect(api.bodies).toContainEqual({ scope: "global" });
  });

  it("says why a refused change failed and keeps the host listed", async () => {
    api.hosts = [learned("stay.test")];
    show();
    await screen.findByText("stay.test");
    api.refuse = "Not allowed";
    await fireEvent.click(
      screen.getByRole("button", {
        name: "Never decrypt stay.test in this workspace",
      }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent("Not allowed");
    expect(screen.getByText("stay.test")).toBeInTheDocument();
  });

  it("reads the list again when another part of the window changed it", async () => {
    show();
    await screen.findByText(/^None\./);
    api.hosts = [learned("late.test")];
    announceLearnedChange("w-web");
    expect(await screen.findByText("late.test")).toBeInTheDocument();
  });

  it("ignores a change announced for another workspace", async () => {
    show();
    await screen.findByText(/^None\./);
    api.hosts = [learned("late.test")];
    announceLearnedChange("w-other");
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByText("late.test")).toBeNull();
  });

  it("says why the list could not be read", async () => {
    api.down = true;
    show();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Couldn't read this list.",
    );
  });
});

describe("a list left open on a page", () => {
  const START = Date.parse("2026-01-01T00:00:00Z");

  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(START);
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });

  const hostLeftAlone = (secs: number) =>
    learned("pinned.example", {
      passed_through: true,
      expires_in_secs: secs,
      first_rejected_at: START,
      last_rejected_at: START,
      count: 3,
    });

  it("counts the time left and the age down", async () => {
    api.hosts = [hostLeftAlone(7_200)];
    show();
    await vi.advanceTimersByTimeAsync(0);
    expect(screen.getByText(/in 2 hours/)).toBeInTheDocument();
    expect(screen.getByText(/first just now/)).toBeInTheDocument();
    await vi.advanceTimersByTimeAsync(3_600_000);
    expect(screen.getByText(/in 1 hour\b/)).toBeInTheDocument();
    expect(screen.getByText(/first 1 hour ago/)).toBeInTheDocument();
  });

  it("reads the list again when the time left of a host runs out", async () => {
    api.hosts = [hostLeftAlone(60)];
    show();
    await vi.advanceTimersByTimeAsync(0);
    const reads = () => api.calls.filter((c) => c.startsWith("GET")).length;
    expect(reads()).toBe(1);
    api.hosts = [
      { ...hostLeftAlone(60), passed_through: false, expires_in_secs: null },
    ];
    await vi.advanceTimersByTimeAsync(60_000);
    expect(reads()).toBe(2);
    expect(screen.getByText("pinned.example").closest("li")).toHaveTextContent(
      /; decrypted Make permanent here/,
    );
  });
});
