// SPDX-License-Identifier: AGPL-3.0-or-later
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { narrowest } from "#lib/decision/model.ts";
import { FakeInbox, FakeSource, request } from "#lib/testing/fake-inbox.ts";
import {
  PendingStore,
  groupRows,
  limitGroups,
  type Row,
} from "./pending.svelte.ts";

function setup(over: { pollMs?: number; slowPollMs?: number } = {}) {
  const inbox = new FakeInbox();
  const source = new FakeSource();
  const counts: number[] = [];
  const store = new PendingStore({
    api: inbox as never,
    source,
    now: () => 42,
    onCount: (n) => counts.push(n),
    ...over,
  });
  return { inbox, source, store, counts };
}

afterEach(() => vi.restoreAllMocks());

const rowOf = (store: PendingStore, id: number): Row => {
  const row = store.rows.find((r) => r.request.id === id);
  if (!row) throw new Error(`no row ${id}`);
  return row;
};

describe("groupRows", () => {
  it("groups by domain, newest group first, newest row first inside", () => {
    const rows: Row[] = [
      { request: request(1), domain: "a.com" },
      { request: request(2), domain: "b.com" },
      { request: request(3), domain: "a.com" },
      { request: request(4, { first_seen: 1_000_010 }), domain: "c.com" },
    ];
    const groups = groupRows(rows);
    expect(groups.map((g) => g.domain)).toEqual(["c.com", "a.com", "b.com"]);
    expect(groups[1]?.rows.map((r) => r.request.id)).toEqual([3, 1]);
  });

  it("is empty for no rows", () => {
    expect(groupRows([])).toEqual([]);
  });
});

describe("limitGroups", () => {
  const rows = (n: number, domain: string, from = 1): Row[] =>
    Array.from({ length: n }, (_, i) => ({
      request: request(from + i),
      domain,
    }));
  const groups = groupRows([...rows(3, "a.com", 1), ...rows(2, "b.com", 10)]);

  it("keeps the first rows in order, with each group's full count", () => {
    const shown = limitGroups(groups, 4);
    expect(shown.map((g) => [g.domain, g.rows.length, g.total])).toEqual([
      [
        groups[0]?.domain,
        Math.min(4, groups[0]?.rows.length ?? 0),
        groups[0]?.rows.length,
      ],
      [
        groups[1]?.domain,
        4 - (groups[0]?.rows.length ?? 0),
        groups[1]?.rows.length,
      ],
    ]);
  });

  it("drops groups that have no row left, and shows everything when the limit is large", () => {
    expect(limitGroups(groups, 2)).toHaveLength(1);
    expect(limitGroups(groups, 0)).toEqual([]);
    expect(limitGroups(groups, 99).flatMap((g) => g.rows)).toHaveLength(5);
  });
});

describe("refresh", () => {
  it("loads the groups and tells the badge the count", async () => {
    const { inbox, store, counts } = setup();
    inbox.add(request(1), "example.com");
    inbox.add(request(2, { workspace: "other" as never }), "example.com");
    await store.refresh();
    expect(store.status).toBe("ready");
    expect(store.count).toBe(2);
    expect(store.groups).toHaveLength(1);
    expect(store.workspaces).toEqual(["demo", "other"]);
    expect(counts).toEqual([2]);
  });

  it("names the workspaces whose list is full, from the limit the service reports", async () => {
    const { inbox, store } = setup();
    inbox.openLimit = 2;
    inbox.add(request(1), "example.com");
    inbox.add(request(2), "example.com");
    inbox.add(request(3, { workspace: "other" as never }), "example.com");
    expect(store.full).toEqual([]);
    await store.refresh();
    expect(store.openLimit).toBe(2);
    expect(store.full).toEqual(["demo"]);
  });

  it("says it failed on the first failure, and keeps what it has after a later one", async () => {
    const { inbox, store } = setup();
    inbox.down = true;
    await store.refresh();
    expect(store.status).toBe("failed");
    expect(store.loadError).toBe("Puddle's service isn't answering.");
    inbox.down = false;
    inbox.add(request(1));
    await store.refresh();
    expect(store.status).toBe("ready");
    expect(store.loadError).toBeNull();
    inbox.down = true;
    await store.refresh();
    expect(store.status).toBe("ready");
    expect(store.count).toBe(1);
    // The list is kept, but the screen is told it may be out of date.
    expect(store.loadError).toBe("Puddle's service isn't answering.");
  });

  it("treats a non-OK answer like a failure", async () => {
    const { inbox, store } = setup();
    vi.spyOn(inbox, "GET").mockImplementation((async () => ({
      error: {},
      response: { status: 500, ok: false },
    })) as never);
    await store.refresh();
    expect(store.status).toBe("failed");
    expect(store.loadError).toBe("Puddle's service hit an error (status 500).");
  });

  it("shares a run between concurrent calls and runs once more afterwards", async () => {
    const { inbox, store } = setup();
    inbox.add(request(1));
    const a = store.refresh();
    const b = store.refresh();
    expect(b).toBe(a);
    await a;
    await vi.waitFor(() =>
      expect(inbox.calls.filter((c) => c === "GET /api/inbox")).toHaveLength(2),
    );
  });

  it("blocks the rows the service names and no others, and reads no settings itself", async () => {
    const { inbox, store } = setup();
    inbox.add(
      request(1, { host: "192.168.1.10", blocked_by: "private" }),
      "192.168.1.10",
    );
    // Local addresses the service did not name: their toggle is on, so nothing blocks them.
    inbox.add(request(2, { host: "10.0.0.5" }), "10.0.0.5");
    inbox.add(request(3, { host: "0.0.0.0" }), "0.0.0.0");
    inbox.add(request(4, { host: "100.64.0.1" }), "100.64.0.1");
    await store.refresh();
    expect(store.blockedBy(rowOf(store, 1).request)).toBe("private");
    for (const id of [2, 3, 4]) {
      expect(store.blockedBy(rowOf(store, id).request)).toBeNull();
    }
    expect(inbox.calls.filter((c) => c.includes("settings"))).toHaveLength(0);
  });

  it("blocks a company-network destination the service named, by that toggle alone", async () => {
    const { inbox, store } = setup();
    inbox.add(
      request(1, {
        host: "100.64.3.7",
        blocked_by: "company_network",
        company_signal: "vpn_route",
      }),
      "100.64.3.7",
    );
    await store.refresh();
    expect(store.blockedBy(rowOf(store, 1).request)).toBe("company_network");
    // Once the toggle is on the service names no blocker, and nothing in the browser takes over.
    inbox.open[0]!.request.blocked_by = null;
    await store.refresh();
    expect(store.blockedBy(rowOf(store, 1).request)).toBeNull();
  });
});

describe("events", () => {
  it("draws one held request when it is asked for by name, and leaves the others held", async () => {
    const { inbox, source, store } = setup();
    inbox.add(request(1), "example.com");
    store.start();
    await vi.waitFor(() => expect(store.status).toBe("ready"));
    for (const id of [2, 3]) {
      source.emit({
        type: "pending_opened",
        request: request(id, { host: `h${id}.other.org` }),
        registrable_domain: "other.org",
      });
    }
    expect(store.held).toBe(2);
    store.show(3);
    expect(store.held).toBe(1);
    expect(store.visible.map((r) => r.request.id).sort()).toEqual([1, 3]);
    store.show(99);
    expect(store.held).toBe(1);
  });

  it("opens, updates and closes rows in place without a refetch", async () => {
    const { inbox, source, store, counts } = setup();
    inbox.add(request(1), "example.com");
    store.start();
    await vi.waitFor(() => expect(store.status).toBe("ready"));
    const before = inbox.calls.length;

    source.emit({
      type: "pending_opened",
      request: request(2, { host: "x.other.org" }),
      registrable_domain: "other.org",
    });
    // The arrival is held: the drawn groups stay as the user saw them until asked.
    expect(store.groups.map((g) => g.domain)).toEqual(["example.com"]);
    expect(store.held).toBe(1);
    store.showHeld();
    expect(store.groups.map((g) => g.domain).sort()).toEqual([
      "example.com",
      "other.org",
    ]);
    expect(store.held).toBe(0);
    source.emit({ type: "pending_updated", id: 2, attempts: 5, last_seen: 77 });
    expect(rowOf(store, 2).request).toMatchObject({
      attempts: 5,
      last_seen: 77,
    });
    source.emit({
      type: "pending_updated",
      id: 99,
      attempts: 5,
      last_seen: 77,
    });
    source.emit({
      type: "pending_closed",
      id: 1,
      state: "allowed",
      rule_id: 4,
    });
    expect(store.rows.map((r) => r.request.id)).toEqual([2]);
    source.emit({
      type: "status_changed",
      workspace: "demo",
      status: "running",
    });
    source.emit({
      type: "pending_opened",
      request: request(2),
      registrable_domain: "other.org",
    });
    expect(store.count).toBe(1);
    expect(counts.at(-1)).toBe(1);

    // Events change the list in place: no refetch.
    expect(
      inbox.calls.slice(before).filter((c) => c === "GET /api/inbox"),
    ).toEqual([]);
  });

  it("looks up the group when an opened event doesn't carry it", async () => {
    vi.useFakeTimers();
    try {
      const { inbox, source, store } = setup();
      store.start();
      await vi.advanceTimersByTimeAsync(0);
      inbox.add(request(5), "example.com");
      source.emit({ type: "pending_opened", request: request(5) });
      expect(store.count).toBe(0);
      await vi.advanceTimersByTimeAsync(200);
      expect(store.count).toBe(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("takes the blocking toggle of a local request that arrives live from the refetch it triggers", async () => {
    const { inbox, source, store } = setup();
    store.start();
    await vi.waitFor(() => expect(store.status).toBe("ready"));
    inbox.add(
      request(8, { host: "10.1.1.1", blocked_by: "private" }),
      "10.1.1.1",
    );
    source.emit({
      type: "pending_opened",
      request: request(8, { host: "10.1.1.1" }),
      registrable_domain: "10.1.1.1",
    });
    await vi.waitFor(() =>
      expect(store.blockedBy(rowOf(store, 8).request)).toBe("private"),
    );
  });

  it("applies events that arrive during a refetch after it, so nothing is lost", async () => {
    const { inbox, source, store } = setup();
    inbox.add(request(1), "example.com");
    store.start();
    await vi.waitFor(() => expect(store.status).toBe("ready"));

    let release: () => void = () => undefined;
    const gate = new Promise<void>((r) => (release = r));
    const get = inbox.GET;
    vi.spyOn(inbox, "GET").mockImplementation((async (path: string) => {
      const out = await get(path);
      if (path === "/api/inbox") await gate;
      return out;
    }) as never);
    source.resync();
    source.emit({
      type: "pending_closed",
      id: 1,
      state: "allowed",
      rule_id: 1,
    });
    expect(store.count).toBe(1);
    release();
    await vi.waitFor(() => expect(store.count).toBe(0));
  });
});

describe("converging after the stream is lost", () => {
  it("a resync fetches what happened meanwhile", async () => {
    const { inbox, source, store } = setup();
    inbox.add(request(1), "example.com");
    store.start();
    await vi.waitFor(() => expect(store.count).toBe(1));
    // The stream is down: three requests open and one is decided elsewhere, with no events.
    inbox.add(request(2), "example.com");
    inbox.add(request(3), "example.com");
    inbox.open = inbox.open.filter((o) => o.request.id !== 1);
    source.resync();
    await vi.waitFor(() =>
      expect(store.rows.map((r) => r.request.id).sort()).toEqual([2, 3]),
    );
  });
});

describe("polling", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("polls while no pending events come, slows down once they do, and stops when stopped", async () => {
    const { inbox, source, store } = setup({
      pollMs: 1000,
      slowPollMs: 10_000,
    });
    const stop = store.start();
    await vi.advanceTimersByTimeAsync(0);
    const polls = () =>
      inbox.calls.filter((c) => c === "GET /api/inbox").length;
    expect(polls()).toBe(1);
    await vi.advanceTimersByTimeAsync(1000);
    expect(polls()).toBe(2);

    inbox.add(request(1), "example.com");
    await vi.advanceTimersByTimeAsync(1000);
    expect(store.count).toBe(1);

    source.emit({ type: "pending_updated", id: 1, attempts: 2, last_seen: 5 });
    await vi.advanceTimersByTimeAsync(1000); // the already-scheduled tick still fires
    const afterSwitch = polls();
    await vi.advanceTimersByTimeAsync(5000);
    expect(polls()).toBe(afterSwitch);
    await vi.advanceTimersByTimeAsync(5000);
    expect(polls()).toBe(afterSwitch + 1);

    stop();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(polls()).toBe(afterSwitch + 1);
    expect(source.listeners.size).toBe(0);
  });

  it("works without a source", async () => {
    const inbox = new FakeInbox();
    const store = new PendingStore({ api: inbox as never, pollMs: 500 });
    const stop = store.start();
    await vi.advanceTimersByTimeAsync(600);
    expect(inbox.calls.length).toBeGreaterThan(1);
    stop();
  });

  it("a poll still in flight when it is stopped schedules nothing more", async () => {
    const { inbox, store } = setup({ pollMs: 1000 });
    const stop = store.start();
    await vi.advanceTimersByTimeAsync(0);
    let release!: () => void;
    const gate = new Promise<void>((resolve) => (release = resolve));
    const read = inbox.GET;
    vi.spyOn(inbox, "GET").mockImplementation((async (
      ...args: Parameters<typeof read>
    ) => {
      await gate;
      return read(...args);
    }) as never);
    await vi.advanceTimersByTimeAsync(1000);
    stop();
    release();
    await vi.advanceTimersByTimeAsync(0);
    const reads = inbox.calls.length;
    await vi.advanceTimersByTimeAsync(120_000);
    expect(inbox.calls.length).toBe(reads);
  });

  it("stopped before the first load finishes, it never schedules a poll", async () => {
    const inbox = new FakeInbox();
    const store = new PendingStore({ api: inbox as never, pollMs: 500 });
    const stop = store.start();
    stop();
    await vi.advanceTimersByTimeAsync(5000);
    expect(inbox.calls.filter((c) => c === "GET /api/inbox")).toHaveLength(1);
  });
});

describe("decide", () => {
  async function loaded() {
    const s = setup();
    s.inbox.add(request(1, { host: "a.example.com" }), "example.com");
    s.inbox.add(request(2, { host: "b.example.com" }), "example.com");
    s.inbox.add(
      request(3, { host: "a.example.com", workspace: "other" as never }),
      "example.com",
    );
    await s.store.refresh();
    return s;
  }

  it("approves one host in one workspace and records it for undo", async () => {
    const { store, inbox } = await loaded();
    const result = await store.decide(
      rowOf(store, 1),
      narrowest("allow"),
      false,
    );
    expect(result).toMatchObject({
      ok: true,
      decided: {
        effect: "allow",
        pattern: "a.example.com",
        patternKind: "exact",
        workspace: "demo",
        alsoClosed: 0,
        at: 42,
      },
    });
    expect(inbox.calls).toContain("POST /api/pending/{id}/approve");
    expect(store.rows.map((r) => r.request.id)).toEqual([2, 3]);
    expect(store.decided).toHaveLength(1);
  });

  it("does not bring back a request that was decided while a read was in flight", async () => {
    const { store, inbox, source } = await loaded();
    let release: () => void = () => {};
    const gate = new Promise<void>((done) => (release = done));
    let held = false;
    const slow = new Proxy(inbox, {
      get(target, key) {
        if (key !== "GET") return Reflect.get(target, key) as unknown;
        return async (path: string, init?: unknown) => {
          const answer = await (
            target.GET as unknown as (...a: unknown[]) => Promise<unknown>
          )(path, init);
          if (!held) {
            held = true;
            await gate;
          }
          return answer;
        };
      },
    });
    const again = new PendingStore({
      api: slow as never,
      source,
      now: () => 42,
    });
    const reading = again.refresh();
    await vi.waitFor(() => expect(held).toBe(true));
    const result = await again.decide(
      rowOf(store, 1),
      narrowest("allow"),
      false,
    );
    expect(result.ok).toBe(true);
    release();
    await reading;
    expect(again.rows.map((r) => r.request.id)).toEqual([2, 3]);
  });

  it("closes the other rows the new rule decides (also_closed), for a suffix and a global rule", async () => {
    const { store } = await loaded();
    const result = await store.decide(
      rowOf(store, 1),
      {
        effect: "deny",
        scope: "global",
        ruleSet: null,
        match: "suffix",
        durationSecs: 3600,
      },
      true,
    );
    expect(result).toMatchObject({
      ok: true,
      decided: {
        effect: "deny",
        workspace: null,
        patternKind: "suffix",
        alsoClosed: 2,
        expiresAt: 5_000_000,
      },
    });
    expect(store.count).toBe(0);
  });

  it("puts the rule into a rule set when asked, and says so", async () => {
    const { store } = await loaded();
    const result = await store.decide(
      rowOf(store, 1),
      {
        ...narrowest("allow"),
        ruleSet: { id: 4, name: "Client X", everywhere: false },
      },
      false,
    );
    expect(result).toMatchObject({
      ok: true,
      decided: { workspace: null, ruleSet: "Client X" },
    });
  });

  it("keeps at most eight decided entries, newest first", async () => {
    const { store, inbox } = setup();
    for (let i = 1; i <= 10; i += 1) inbox.add(request(i), `d${i}.com`);
    await store.refresh();
    for (let i = 1; i <= 10; i += 1)
      await store.decide(rowOf(store, i), narrowest("allow"), false);
    expect(store.decided).toHaveLength(8);
    expect(store.decided[0]?.pattern).toBe("h10.example.com");
  });

  it("refuses a global choice that was not confirmed, without calling the API", async () => {
    const { store, inbox } = await loaded();
    const before = inbox.calls.length;
    const result = await store.decide(
      rowOf(store, 1),
      { ...narrowest("allow"), scope: "global" },
      false,
    );
    expect(result).toMatchObject({ ok: false, reason: "invalid" });
    expect(inbox.calls.length).toBe(before);
  });

  it("answers a stale request (409, 404) by refetching", async () => {
    const { store, inbox } = await loaded();
    inbox.nextDecisionStatus = 409;
    inbox.open = inbox.open.filter((o) => o.request.id !== 1);
    const result = await store.decide(
      rowOf(store, 1),
      narrowest("allow"),
      false,
    );
    expect(result).toMatchObject({ ok: false, reason: "stale" });
    await vi.waitFor(() => expect(store.count).toBe(2));
    inbox.nextDecisionStatus = 404;
    expect(
      await store.decide(rowOf(store, 2), narrowest("deny"), false),
    ).toMatchObject({ reason: "stale" });
  });

  it("reports other failures with the server's message, and a dead service", async () => {
    const { store, inbox } = await loaded();
    inbox.nextDecisionStatus = 500;
    expect(
      await store.decide(rowOf(store, 1), narrowest("allow"), false),
    ).toEqual({
      ok: false,
      reason: "failed",
      message: "refused",
    });
    inbox.down = true;
    expect(
      await store.decide(rowOf(store, 1), narrowest("allow"), false),
    ).toMatchObject({
      ok: false,
      reason: "failed",
      message: "Puddle's service isn't answering.",
    });
  });

  it("falls back to a generic message when the error has no body", async () => {
    const { store, inbox } = await loaded();
    vi.spyOn(inbox, "POST").mockImplementation((async () => ({
      response: { status: 500, ok: false },
    })) as never);
    expect(
      await store.decide(rowOf(store, 1), narrowest("allow"), false),
    ).toMatchObject({
      message: "Puddle's service refused the decision.",
    });
  });
});

describe("undo", () => {
  it("deletes the rule and puts the request back in its old place; a rule already gone counts as undone", async () => {
    const { store, inbox } = setup();
    inbox.add(request(1));
    inbox.add(request(2));
    inbox.add(request(3));
    await store.refresh();
    const first = await store.decide(
      rowOf(store, 2),
      narrowest("allow"),
      false,
    );
    const second = await store.decide(
      rowOf(store, 3),
      narrowest("deny"),
      false,
    );
    if (!first.ok || !second.ok) throw new Error("decide failed");
    expect(store.count).toBe(1);
    expect(await store.undo(first.decided)).toEqual({ ok: true });
    expect(inbox.rules).toHaveLength(1);
    // Back in the list with its first-seen time, so it sorts where it did, and the decision
    // entry is gone.
    expect(store.rows.map((r) => r.request.host)).toContain("h2.example.com");
    expect(
      store.rows.find((r) => r.request.host === "h2.example.com"),
    ).toMatchObject({
      domain: "example.com",
      request: { state: "requested", first_seen: 1_000_002 },
    });
    expect(store.decided).toHaveLength(1);
    expect(store.groups[0]?.rows.map((r) => r.request.host)).toEqual([
      "h2.example.com",
      "h1.example.com",
    ]);
    // A rule that is already gone: nothing to put back, still undone.
    inbox.rules = [];
    expect(await store.undo(second.decided)).toEqual({ ok: true });
    expect(store.decided).toEqual([]);
    expect(store.count).toBe(2);
  });

  it("restores every request the decision closed, with the blocked state the service reports", async () => {
    const { store, inbox } = setup();
    inbox.add(request(1, { host: "a.example.com" }));
    inbox.add(request(2, { host: "b.example.com" }));
    inbox.add(request(3, { host: "c.other.com" }));
    await store.refresh();
    const wide = await store.decide(
      rowOf(store, 1),
      {
        effect: "deny",
        scope: "global",
        ruleSet: null,
        match: "suffix",
        durationSecs: null,
      },
      true,
    );
    if (!wide.ok) throw new Error("decide failed");
    expect(wide.decided.alsoClosed).toBeGreaterThan(0);
    expect(store.count).toBe(1);
    expect(await store.undo(wide.decided)).toEqual({ ok: true });
    expect(store.count).toBe(1 + 1 + wide.decided.alsoClosed);
    expect(inbox.rules).toHaveLength(0);
  });

  it("asks the service for the group of a reopened request this page did not decide, and lists one the stream already showed only once", async () => {
    const { store, inbox } = setup();
    inbox.add(request(1));
    await store.refresh();
    const decided = await store.decide(
      rowOf(store, 1),
      narrowest("allow"),
      false,
    );
    if (!decided.ok) throw new Error("decide failed");
    // The stream's pending_opened for the new row reaches the page before the reply does.
    const real = inbox.POST;
    vi.spyOn(inbox, "POST").mockImplementation((async (
      ...args: Parameters<typeof real>
    ) => {
      const reply = await real(...args);
      const [request] = (reply.data as { reopened: Row["request"][] }).reopened;
      store.handleEvent({
        type: "pending_opened",
        request,
        registrable_domain: "example.com",
      });
      return reply;
    }) as never);
    expect(await store.undo(decided.decided)).toEqual({ ok: true });
    expect(store.rows.map((r) => r.request.host)).toEqual(["h1.example.com"]);

    // A decision this page does not know the group of (it was not in `closed`): the service says.
    vi.restoreAllMocks();
    const other = await store.decide(
      rowOf(store, 1000),
      narrowest("deny"),
      false,
    );
    if (!other.ok) throw new Error("decide failed");
    expect(await store.undo({ ...other.decided, closed: [] })).toEqual({
      ok: true,
    });
    await vi.waitFor(() =>
      expect(store.rows.map((r) => r.request.host)).toEqual(["h1.example.com"]),
    );
    expect(store.groups[0]?.domain).toBe("example.com");
  });

  it("draws an undone request even when the stream's event reached the page first and held it", async () => {
    const { store, inbox } = setup();
    inbox.add(request(1));
    inbox.add(request(2));
    await store.refresh();
    const decided = await store.decide(
      rowOf(store, 1),
      narrowest("allow"),
      false,
    );
    if (!decided.ok) throw new Error("decide failed");
    const real = inbox.POST;
    vi.spyOn(inbox, "POST").mockImplementation((async (
      ...args: Parameters<typeof real>
    ) => {
      const reply = await real(...args);
      const [reopened] = (reply.data as { reopened: Row["request"][] })
        .reopened;
      store.handleEvent({
        type: "pending_opened",
        request: reopened,
        registrable_domain: "example.com",
      });
      return reply;
    }) as never);
    expect(await store.undo(decided.decided)).toEqual({ ok: true });
    expect(store.held).toBe(0);
    expect(store.visible.map((r) => r.request.host)).toContain(
      "h1.example.com",
    );
  });

  it("draws an undone request whose close event reached the page before the decision's answer", async () => {
    const { store, inbox } = setup();
    inbox.add(request(1));
    inbox.add(request(2));
    await store.refresh();
    const real = inbox.POST.bind(inbox);
    vi.spyOn(inbox, "POST").mockImplementationOnce((async (
      ...args: Parameters<typeof real>
    ) => {
      const reply = await real(...args);
      store.handleEvent({
        type: "pending_closed",
        id: 1,
        state: "allowed",
        rule_id: 1,
      });
      return reply;
    }) as never);
    const decided = await store.decide(
      rowOf(store, 1),
      narrowest("allow"),
      false,
    );
    if (!decided.ok) throw new Error("decide failed");
    expect(decided.decided.closed).toEqual([
      {
        workspace: "demo",
        host: "h1.example.com",
        port: 443,
        domain: "example.com",
      },
    ]);
    expect(await store.undo(decided.decided)).toEqual({ ok: true });
    expect(store.visible.map((r) => r.request.host)).toEqual([
      "h1.example.com",
      "h2.example.com",
    ]);
    expect(store.held).toBe(0);
  });

  it("draws an undone request it has to ask the service the group of, next to rows already drawn", async () => {
    const { store, inbox } = setup();
    inbox.add(request(1));
    inbox.add(request(2));
    await store.refresh();
    const decided = await store.decide(
      rowOf(store, 1),
      narrowest("allow"),
      false,
    );
    if (!decided.ok) throw new Error("decide failed");
    expect(await store.undo({ ...decided.decided, closed: [] })).toEqual({
      ok: true,
    });
    await vi.waitFor(() =>
      expect(store.visible.map((r) => r.request.host).sort()).toEqual([
        "h1.example.com",
        "h2.example.com",
      ]),
    );
    expect(store.held).toBe(0);
  });

  /**
   * A store whose next read of the inbox takes its answer from the service at once and delivers it
   * only on `release`: the read a poll had under way when the user pressed Undo.
   */
  async function withAReadUnderWay() {
    const { store, inbox } = setup();
    inbox.add(request(1));
    inbox.add(request(2));
    await store.refresh();
    const decided = await store.decide(
      rowOf(store, 1),
      narrowest("allow"),
      false,
    );
    if (!decided.ok) throw new Error("decide failed");
    let release: () => void = () => {};
    const gate = new Promise<void>((done) => (release = done));
    let answered = false;
    const real = inbox.GET.bind(inbox);
    vi.spyOn(inbox, "GET").mockImplementationOnce((async (
      ...args: Parameters<typeof real>
    ) => {
      const answer = await real(...args);
      answered = true;
      await gate;
      return answer;
    }) as never);
    const reading = store.refresh();
    await vi.waitFor(() => expect(answered).toBe(true));
    return { store, inbox, decided: decided.decided, reading, release };
  }

  it("keeps an undone request drawn when a read from before the undo lands after it", async () => {
    const { store, decided, reading, release } = await withAReadUnderWay();
    expect(await store.undo(decided)).toEqual({ ok: true });
    release();
    await reading;
    expect(store.visible.map((r) => r.request.host)).toEqual([
      "h1.example.com",
      "h2.example.com",
    ]);
    expect(store.held).toBe(0);
  });

  it("keeps it drawn when the stream's event for it arrived during that read", async () => {
    const { store, inbox, decided, reading, release } =
      await withAReadUnderWay();
    const real = inbox.POST.bind(inbox);
    vi.spyOn(inbox, "POST").mockImplementationOnce((async (
      ...args: Parameters<typeof real>
    ) => {
      const reply = await real(...args);
      const [reopened] = (reply.data as { reopened: Row["request"][] })
        .reopened;
      store.handleEvent({
        type: "pending_opened",
        request: reopened,
        registrable_domain: "example.com",
      });
      return reply;
    }) as never);
    expect(await store.undo(decided)).toEqual({ ok: true });
    release();
    await reading;
    expect(store.visible.map((r) => r.request.host)).toEqual([
      "h1.example.com",
      "h2.example.com",
    ]);
    expect(store.held).toBe(0);
  });

  it("does not bring an undone request back once it is decided again during the same read", async () => {
    const { store, decided, reading, release } = await withAReadUnderWay();
    expect(await store.undo(decided)).toEqual({ ok: true });
    const back = store.rows.find((r) => r.request.host === "h1.example.com");
    if (!back) throw new Error("the undone request is not listed");
    const again = await store.decide(back, narrowest("allow"), false);
    expect(again.ok).toBe(true);
    release();
    await reading;
    expect(store.rows.map((r) => r.request.host)).toEqual(["h2.example.com"]);
  });

  it("keeps the entry and says so when the service refuses or is down", async () => {
    const { store, inbox } = setup();
    inbox.add(request(1));
    await store.refresh();
    const r = await store.decide(rowOf(store, 1), narrowest("allow"), false);
    if (!r.ok) throw new Error("decide failed");
    vi.spyOn(inbox, "POST").mockImplementation((async () => ({
      response: { status: 500, ok: false },
    })) as never);
    expect(await store.undo(r.decided)).toEqual({
      ok: false,
      message: "Puddle couldn't undo that.",
    });
    inbox.down = true;
    vi.spyOn(inbox, "POST").mockImplementation((async () => {
      throw new TypeError("down");
    }) as never);
    expect(await store.undo(r.decided)).toMatchObject({ ok: false });
    expect(store.decided).toHaveLength(1);
  });
});

describe("PendingStore.start shared by several screens", () => {
  it("polls once for two holders and stops when the last lets go", () => {
    const calls: string[] = [];
    const api = {
      GET: async (path: string) => {
        calls.push(path);
        return { data: undefined, error: undefined, response: new Response() };
      },
      POST: async () => ({
        data: undefined,
        error: undefined,
        response: new Response(),
      }),
    };
    const store = new PendingStore({ api: api as never, pollMs: 60_000 });
    const stopA = store.start();
    const stopB = store.start();
    expect(calls).toHaveLength(1);
    stopA();
    stopA();
    stopB();
  });
});
