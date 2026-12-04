// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = await vi.hoisted(async () => {
  const fakes = await import("#lib/testing/fake-audit.ts");
  const inbox = await import("#lib/testing/fake-inbox.ts");
  return {
    api: new fakes.FakeAudit(),
    source: new inbox.FakeSource(),
    connection: fakes.connection,
    replaceState: vi.fn(),
  };
});

vi.mock("$app/navigation", () => ({ replaceState: h.replaceState }));
vi.mock("#lib/stores/audit.svelte.ts", async (original) => {
  const mod = await original<typeof import("#lib/stores/audit.svelte.ts")>();
  return {
    ...mod,
    auditStore: new mod.AuditStore({ api: h.api as never, source: h.source }),
  };
});

import { auditStore } from "#lib/stores/audit.svelte.ts";
import { requestRulesStore } from "#lib/stores/request-rules.svelte.ts";
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";
import ActivityPage from "./+page.svelte";

const { api, source, connection, replaceState } = h;

function seed() {
  const now = Date.now();
  api.workspaces = ["shop", "api"];
  api.entries = [
    connection(1, {
      workspace_id: "w-shop",
      host: "github.com",
      ts: now - 1000,
    }),
    connection(2, {
      workspace_id: "w-api",
      host: "evil.test",
      decision: "deny",
      ts: now - 900,
    }),
    connection(3, {
      workspace_id: "w-shop",
      host: "crates.io",
      ts: now - 800,
    }),
  ];
}

beforeEach(() => {
  seed();
  api.queries = [];
  api.down = false;
  api.failNext = null;
  api.pageRows = null;
  replaceState.mockClear();
  window.history.replaceState({}, "", "/activity");
  auditStore.status = "loading";
  auditStore.loadError = null;
  auditStore.entries = [];
  auditStore.held = [];
  auditStore.live = true;
  auditStore.following = true;
  for (const t of [...toasts.items]) toasts.dismiss(t.id);
});
afterEach(cleanup);

const rows = () => document.querySelectorAll("tbody tr.row");
const hosts = () =>
  [...rows()].map((r) => r.querySelectorAll("td")[3]?.textContent?.trim());

async function open() {
  render(ActivityPage);
  await waitFor(() => expect(rows().length).toBeGreaterThan(0));
}

describe("the activity page", () => {
  it("reads the newest records for the default range and shows them", async () => {
    await open();
    expect(
      screen.getByRole("heading", { level: 1, name: "Activity" }),
    ).toBeInTheDocument();
    expect(hosts()).toEqual([
      "crates.io:443",
      "evil.test:443",
      "github.com:443",
    ]);
    expect(api.queries[0]?.from).toBeGreaterThan(0);
    expect(screen.getByText(/3\s+records/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Clear filters" })).toBeNull();
  });
  it("says it is loading first", () => {
    render(ActivityPage);
    expect(screen.getByText(/Loading activity/)).toBeInTheDocument();
  });

  it("adds the day to yesterday's times once the clock passes midnight", async () => {
    // Tonight, so the record also falls inside the default range the store reads.
    const tonight = new Date();
    tonight.setHours(23, 59, 30, 0);
    const beforeMidnight = tonight.getTime();
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
    try {
      vi.setSystemTime(beforeMidnight);
      api.entries = [
        connection(1, { host: "github.com", ts: beforeMidnight - 10_000 }),
      ];
      // Testing Library's waitFor polls with the faked setInterval; vi.waitFor drives it.
      render(ActivityPage);
      const shown = () => rows()[0]?.querySelector("time")?.textContent?.trim();
      await vi.waitFor(() => expect(shown()).toBeDefined());
      expect(shown()).not.toMatch(/, /);
      vi.setSystemTime(beforeMidnight + 60_000);
      await vi.advanceTimersByTimeAsync(60_000);
      expect(shown()).toMatch(/, /);
    } finally {
      vi.useRealTimers();
    }
  });
  it("starts from the filters in the address", async () => {
    window.history.replaceState(
      {},
      "",
      "/activity?workspace=w-shop&type=connection&outcome=allow&q=git&range=all",
    );
    await open();
    expect(api.queries[0]).toMatchObject({
      workspace: "w-shop",
      type: "connection",
      outcome: "allow",
      q: "git",
      limit: 200,
    });
    expect(api.queries[0]?.from).toBeUndefined();
    expect(hosts()).toEqual(["github.com:443"]);
    expect(screen.getByLabelText("Search")).toHaveValue("git");
    expect(screen.getByLabelText("Workspace")).toHaveValue("w-shop");
    expect(screen.getByLabelText("Time range")).toHaveValue("all");
  });
  it("offers the workspaces, and one the address names that no longer exists", async () => {
    window.history.replaceState({}, "", "/activity?workspace=w-gone");
    render(ActivityPage);
    await waitFor(() =>
      expect(
        [...screen.getByLabelText("Workspace").querySelectorAll("option")].map(
          (o) => o.textContent,
        ),
      ).toEqual(["All workspaces", "api", "shop", "w-gone"]),
    );
  });
  it("labels a filtered workspace that is gone with its id and (deleted), and keeps the id in the address", async () => {
    workspaces.status = "ready";
    try {
      window.history.replaceState({}, "", "/activity?workspace=w-gone");
      render(ActivityPage);
      await waitFor(() =>
        expect(
          [
            ...screen.getByLabelText("Workspace").querySelectorAll("option"),
          ].map((o) => o.textContent),
        ).toEqual(["All workspaces", "api", "shop", "w-gone (deleted)"]),
      );
      expect(screen.getByLabelText("Workspace")).toHaveValue("w-gone");
    } finally {
      workspaces.status = "loading";
    }
  });
  it("labels a filtered workspace that is gone with the name its entries kept", async () => {
    workspaces.status = "ready";
    try {
      api.entries = [
        {
          ...connection(9, {
            workspace_id: "w-gone",
            host: "github.com",
            ts: Date.now() - 500,
          }),
          workspace_name: "Old shop",
        },
      ];
      window.history.replaceState({}, "", "/activity?workspace=w-gone");
      render(ActivityPage);
      await waitFor(() =>
        expect(
          [
            ...screen.getByLabelText("Workspace").querySelectorAll("option"),
          ].map((o) => o.textContent),
        ).toContain("Old shop (deleted)"),
      );
    } finally {
      workspaces.status = "loading";
    }
  });
  it("reads again on a select change and keeps the address in step", async () => {
    await open();
    await fireEvent.change(screen.getByLabelText("Outcome"), {
      target: { value: "deny" },
    });
    await waitFor(() => expect(hosts()).toEqual(["evil.test:443"]));
    expect(api.queries.at(-1)).toMatchObject({ outcome: "deny" });
    expect(replaceState).toHaveBeenLastCalledWith("/activity?outcome=deny", {});
    await fireEvent.change(screen.getByLabelText("Time range"), {
      target: { value: "7d" },
    });
    await fireEvent.change(screen.getByLabelText("Type"), {
      target: { value: "connection" },
    });
    await waitFor(() =>
      expect(replaceState).toHaveBeenLastCalledWith(
        "/activity?type=connection&outcome=deny&range=7d",
        {},
      ),
    );
  });
  it("waits for a pause in typing before it reads the search", async () => {
    await open();
    const asked = api.queries.length;
    const host = screen.getByLabelText("Search");
    await fireEvent.input(host, { target: { value: "c" } });
    await fireEvent.input(host, { target: { value: "crates" } });
    expect(api.queries).toHaveLength(asked);
    await waitFor(() => expect(hosts()).toEqual(["crates.io:443"]));
    expect(api.queries).toHaveLength(asked + 1);
    expect(replaceState).toHaveBeenLastCalledWith("/activity?q=crates", {});
  });
  it("finds a record by its method, path or reason as well as its host", async () => {
    api.entries.push(
      connection(4, {
        workspace_id: "w-api",
        host: "files.test",
        method: "POST",
        path: "/Upload/Report",
        reason: "request_rule",
        ts: Date.now(),
      }),
    );
    await open();
    const search = screen.getByLabelText("Search");
    for (const text of ["post", "upload/report", "REQUEST_RULE"]) {
      await fireEvent.input(search, { target: { value: text } });
      await fireEvent.submit(screen.getByRole("search"));
      await waitFor(() => expect(hosts()).toEqual(["files.test:443"]));
    }
  });
  it("links a refusing rule that still exists and marks one that is gone", async () => {
    vi.spyOn(requestRulesStore, "refresh").mockResolvedValue();
    requestRulesStore.status = "ready";
    requestRulesStore.rules = [{ id: 7 } as never];
    api.entries = [
      connection(4, {
        host: "files.test",
        decision: "deny",
        reason: "request_rule",
        request_rule: 7,
        method: "POST",
        path: "/upload",
        ts: Date.now(),
      }),
      connection(5, {
        host: "gone.test",
        decision: "deny",
        reason: "request_rule",
        request_rule: 8,
        method: "POST",
        path: "/upload",
        ts: Date.now() - 100,
      }),
    ];
    await open();
    const link = screen.getByRole("link", { name: "method and path rule 7" });
    expect(link).toHaveAttribute("href", "/rules?request-rule=7");
    expect(
      screen.getByText(/method and path rule 8 \(deleted\)/),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("link", { name: "method and path rule 8" }),
    ).toBeNull();
    vi.restoreAllMocks();
  });
  it("reads at once on Enter in the search field", async () => {
    await open();
    const host = screen.getByLabelText("Search");
    await fireEvent.input(host, { target: { value: "evil" } });
    await fireEvent.submit(screen.getByRole("search"));
    await waitFor(() => expect(hosts()).toEqual(["evil.test:443"]));
  });
  it("clears the filters back to the default view", async () => {
    window.history.replaceState({}, "", "/activity?workspace=w-api&range=all");
    await open();
    await fireEvent.click(
      screen.getByRole("button", { name: "Clear filters" }),
    );
    await waitFor(() => expect(rows()).toHaveLength(3));
    expect(replaceState).toHaveBeenLastCalledWith("/activity", {});
    expect(screen.getByLabelText("Workspace")).toHaveValue("");
    expect(screen.queryByRole("button", { name: "Clear filters" })).toBeNull();
  });
  it("still works when the address cannot be updated yet", async () => {
    replaceState.mockImplementationOnce(() => {
      throw new Error("router not ready");
    });
    await open();
    await fireEvent.change(screen.getByLabelText("Outcome"), {
      target: { value: "allow" },
    });
    await waitFor(() => expect(hosts()).toHaveLength(2));
  });

  describe("when there is nothing to show", () => {
    it("says what a filter found", async () => {
      window.history.replaceState({}, "", "/activity?q=nothing-like-it");
      render(ActivityPage);
      await screen.findByText("No records match");
      expect(screen.getByText(/in last 24 hours matches/)).toBeInTheDocument();
    });
    it("offers the last 7 days, with their count, when only older records exist", async () => {
      api.entries = [
        connection(1, { host: "old.test", ts: Date.now() - 3 * 86_400_000 }),
        connection(2, { host: "older.test", ts: Date.now() - 4 * 86_400_000 }),
      ];
      render(ActivityPage);
      const button = await screen.findByRole("button", {
        name: /Show the last 7 days \(2\s+records\)/,
      });
      await fireEvent.click(button);
      await waitFor(() => expect(rows()).toHaveLength(2));
      expect(screen.getByLabelText("Time range")).toHaveValue("7d");
    });
    it("does not count the last 7 days again for every key typed in Search", async () => {
      api.entries = [
        connection(1, { host: "old.test", ts: Date.now() - 3 * 86_400_000 }),
      ];
      render(ActivityPage);
      await screen.findByRole("button", { name: /Show the last 7 days/ });
      const reads = api.queries.length;
      await fireEvent.input(screen.getByLabelText("Search"), {
        target: { value: "zzz" },
      });
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(api.queries).toHaveLength(reads);
    });
    it("says a single record in the last 7 days in the singular", async () => {
      api.entries = [
        connection(1, { host: "old.test", ts: Date.now() - 3 * 86_400_000 }),
      ];
      render(ActivityPage);
      expect(
        await screen.findByRole("button", {
          name: /Show the last 7 days \(1\s+record\)/,
        }),
      ).toBeInTheDocument();
    });
    it("says 'at least' when the last 7 days hold more than one page", async () => {
      api.entries = Array.from({ length: 205 }, (_, i) =>
        connection(i + 1, { ts: Date.now() - 3 * 86_400_000 }),
      );
      render(ActivityPage);
      expect(
        await screen.findByRole("button", {
          name: /Show the last 7 days \(200\+\s+records\)/,
        }),
      ).toBeInTheDocument();
    });
    it("says nothing has been recorded when no filter is set", async () => {
      api.entries = [];
      window.history.replaceState({}, "", "/activity?range=all");
      render(ActivityPage);
      await screen.findByText("Nothing recorded yet");
      expect(screen.getByText(/0\s+records/)).toBeInTheDocument();
    });
    it("keeps the records but says they may be out of date when a read fails", async () => {
      await open();
      api.down = true;
      await auditStore.catchUp();
      expect(
        await screen.findByText(/Couldn't refresh the activity log/),
      ).toBeInTheDocument();
      expect(rows()).toHaveLength(3);
    });
    it("offers to try again when the log can't be read", async () => {
      api.down = true;
      render(ActivityPage);
      await screen.findByText(
        /Couldn't read the activity log\. Puddle's service isn't answering\./,
      );
      api.down = false;
      await fireEvent.click(screen.getByRole("button", { name: "Try again" }));
      await waitFor(() => expect(rows()).toHaveLength(3));
    });
  });

  describe("live", () => {
    it("adds a record that arrives while the page is at the top", async () => {
      await open();
      api.entries.push(connection(4, { host: "new.test", ts: Date.now() }));
      source.emit({ type: "audit_appended", id: 4 });
      await waitFor(() => expect(hosts()[0]).toBe("new.test:443"));
    });
    it("holds records back once the user scrolls away, and shows them on request", async () => {
      await open();
      const region = screen.getByRole("region", { name: "Activity records" });
      region.scrollTop = 200;
      await fireEvent.scroll(region);
      await waitFor(() => expect(auditStore.following).toBe(false));
      api.entries.push(connection(4, { host: "new.test", ts: Date.now() }));
      source.emit({ type: "audit_appended", id: 4 });
      const button = await screen.findByRole("button", {
        name: /1 new\s+record: show/,
      });
      expect(hosts()[0]).toBe("crates.io:443");
      await fireEvent.click(button);
      await waitFor(() => expect(hosts()[0]).toBe("new.test:443"));
      expect(screen.queryByRole("button", { name: /new\s+record/ })).toBeNull();
    });
    it("says how many are waiting", async () => {
      await open();
      auditStore.setFollowing(false);
      api.entries.push(
        connection(4, { ts: Date.now() }),
        connection(5, { ts: Date.now() }),
      );
      source.emit({ type: "audit_appended", id: 5 });
      await screen.findByRole("button", { name: /2 new\s+records: show/ });
    });
    it("stops reading with Live off, and reads again with it on", async () => {
      await open();
      const live = screen.getByRole("checkbox", { name: "Live" });
      expect(live).toBeChecked();
      await fireEvent.click(live);
      expect(auditStore.live).toBe(false);
      api.entries.push(connection(4, { host: "new.test", ts: Date.now() }));
      source.emit({ type: "audit_appended", id: 4 });
      await Promise.resolve();
      expect(hosts()).toHaveLength(3);
      await fireEvent.click(live);
      await waitFor(() => expect(hosts()[0]).toBe("new.test:443"));
    });
  });

  describe("export", () => {
    let blobs: Blob[];
    let clicked: { download: string; href: string }[];
    beforeEach(() => {
      blobs = [];
      clicked = [];
      vi.spyOn(URL, "createObjectURL").mockImplementation(
        (blob: Blob | MediaSource) => {
          blobs.push(blob as Blob);
          return `blob:test/${blobs.length}`;
        },
      );
      vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
      vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(
        function (this: HTMLAnchorElement) {
          clicked.push({ download: this.download, href: this.href });
        },
      );
    });
    afterEach(() => {
      vi.restoreAllMocks();
      api.gate = null;
    });

    it("leaves no link and no file in memory when the browser blocks the download", async () => {
      const revoke = vi.mocked(URL.revokeObjectURL);
      vi.mocked(HTMLAnchorElement.prototype.click).mockImplementation(() => {
        throw new Error("blocked");
      });
      await open();
      await fireEvent.click(screen.getByRole("button", { name: "Export" }));
      await screen.findByText("This browser could not save the export.");
      expect(document.querySelector("a[download]")).toBeNull();
      expect(revoke).toHaveBeenCalledWith("blob:test/1");
    });

    it("saves the filtered records as JSON lines, oldest first", async () => {
      await open();
      await fireEvent.change(screen.getByLabelText("Workspace"), {
        target: { value: "w-shop" },
      });
      await waitFor(() => expect(rows()).toHaveLength(2));
      await fireEvent.click(screen.getByRole("button", { name: "Export" }));
      await screen.findByText(/Saved 2 records as puddle-activity-/);
      expect(clicked).toHaveLength(1);
      expect(clicked[0]?.download).toMatch(/^puddle-activity-.*\.jsonl$/);
      expect(blobs[0]?.type).toBe("application/x-ndjson");
      const lines = (await blobs[0]?.text())?.trimEnd().split("\n") ?? [];
      expect(
        lines.map((l) => (JSON.parse(l) as { host: string }).host),
      ).toEqual(["github.com", "crates.io"]);
      expect(api.queries.at(-1)).toMatchObject({
        workspace: "w-shop",
        after: 0,
      });
    });
    it("says so when nothing matches, and saves no file", async () => {
      api.entries = [];
      window.history.replaceState({}, "", "/activity?range=all");
      render(ActivityPage);
      await screen.findByText("Nothing recorded yet");
      await fireEvent.click(screen.getByRole("button", { name: "Export" }));
      await screen.findByText(/Nothing to export/);
      expect(clicked).toHaveLength(0);
    });
    it("says so when the log can't be read", async () => {
      await open();
      api.failNext = 500;
      await fireEvent.click(screen.getByRole("button", { name: "Export" }));
      await screen.findByText(/couldn't read the log/);
      expect(clicked).toHaveLength(0);
    });
    it("stops an export when the page is left", async () => {
      api.entries = Array.from({ length: 1500 }, (_, i) =>
        connection(i + 1, { ts: Date.now() }),
      );
      api.pageRows = 5;
      render(ActivityPage);
      await waitFor(() => expect(rows().length).toBeGreaterThan(0));
      let release = () => {};
      api.gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      await fireEvent.click(screen.getByRole("button", { name: "Export" }));
      cleanup();
      release();
      await waitFor(() =>
        expect(toasts.items.at(-1)?.message).toBe("Export cancelled."),
      );
      expect(clicked).toHaveLength(0);
    });
    it("shows progress, can be cancelled, and is one at a time", async () => {
      api.entries = Array.from({ length: 1500 }, (_, i) =>
        connection(i + 1, { ts: Date.now() }),
      );
      // The export needs a long log; the page does not need to draw 200 rows of it.
      api.pageRows = 5;
      render(ActivityPage);
      await waitFor(() => expect(rows().length).toBeGreaterThan(0));
      const button = screen.getByRole("button", { name: "Export" });
      let release = () => {};
      api.gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      await fireEvent.click(button);
      expect(button).toBeDisabled();
      await fireEvent.click(button);
      const cancel = await screen.findByRole("button", { name: "Cancel" });
      await fireEvent.click(cancel);
      release();
      await screen.findByText("Export cancelled.");
      expect(clicked).toHaveLength(0);
      expect(button).not.toBeDisabled();
    });
  });
});
