// SPDX-License-Identifier: AGPL-3.0-or-later
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeRules, rule } from "#lib/testing/fake-rules.ts";
import { FakeSource } from "#lib/testing/fake-inbox.ts";
import { RulesStore } from "./rules.svelte.ts";
import { stubApi } from "#lib/testing/stub-api.ts";

let api: FakeRules;
let source: FakeSource;
let changed: number;

function make(pollMs = 10_000, slowPollMs = 60_000) {
  return new RulesStore({
    api: stubApi(api),
    source,
    pollMs,
    slowPollMs,
    onDecidedElsewhere: () => {
      changed += 1;
    },
  });
}

beforeEach(() => {
  api = new FakeRules();
  source = new FakeSource();
  changed = 0;
});
afterEach(() => vi.useRealTimers());

describe("reading", () => {
  it("loads every rule", async () => {
    api.rules = [rule(1), rule(2)];
    const store = make();
    await store.refresh();
    expect(store.status).toBe("ready");
    expect(store.rules.map((r) => r.id)).toEqual([1, 2]);
  });
  it("does not bring back a rule deleted while a read was in flight", async () => {
    api.rules = [rule(1), rule(2)];
    let release: () => void = () => {};
    const gate = new Promise<void>((done) => (release = done));
    let held = false;
    const slow = new Proxy(api, {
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
    const store = new RulesStore({ api: stubApi(slow), source });
    const reading = store.refresh();
    await vi.waitFor(() => expect(held).toBe(true));
    expect(await store.remove(1)).toEqual({ ok: true });
    release();
    await reading;
    await vi.waitFor(() => expect(store.rules.map((r) => r.id)).toEqual([2]));
  });
  it("fails the first read quietly, and keeps what it has after a later failure", async () => {
    api.down = true;
    const store = make();
    await store.refresh();
    expect(store.status).toBe("failed");
    expect(store.loadError).toBe("Puddle's service isn't answering.");
    api.down = false;
    api.rules = [rule(1)];
    await store.refresh();
    expect(store.status).toBe("ready");
    expect(store.loadError).toBeNull();
    api.down = true;
    await store.refresh();
    expect(store.status).toBe("ready");
    expect(store.rules).toHaveLength(1);
    expect(store.loadError).toBe("Puddle's service isn't answering.");
  });
  it("treats an error answer like a failure", async () => {
    api.GET = async () =>
      ({
        error: { error: "internal", message: "x" },
        response: { status: 500, ok: false } as Response,
      }) as never;
    const store = make();
    await store.refresh();
    expect(store.status).toBe("failed");
    expect(store.loadError).toBe("X.");
  });
  it("shares overlapping reads and runs one more after them", async () => {
    const store = make();
    const first = store.refresh();
    void store.refresh();
    void store.refresh();
    await first;
    await vi.waitFor(() => expect(api.calls.length).toBe(2));
  });
});

describe("adding", () => {
  const body = {
    effect: "allow" as const,
    pattern: "*.example.com",
    scope: { type: "global" as const },
  };
  it("puts the new rule first and tells the badge", async () => {
    api.rules = [rule(1)];
    const store = make();
    await store.refresh();
    const result = await store.add(body);
    expect(result.ok).toBe(true);
    expect(store.rules.map((r) => r.pattern)).toEqual([
      ".example.com",
      "h1.example.com",
    ]);
    expect(changed).toBe(1);
  });
  it("hands back a 422 as a pattern error in sentence form", async () => {
    api.refuse = { status: 422, message: "pattern is a public suffix" };
    const result = await make().add(body);
    expect(result).toEqual({
      ok: false,
      field: "pattern",
      message: "Pattern is a public suffix.",
    });
    expect(changed).toBe(0);
  });
  it("hands back any other refusal, and a stopped service, as a form error", async () => {
    api.refuse = { status: 500, message: "boom" };
    expect(await make().add(body)).toMatchObject({
      field: "form",
      message: "Boom.",
    });
    api.down = true;
    expect(await make().add(body)).toMatchObject({ field: "form" });
  });
});

describe("editing", () => {
  const edit = {
    effect: "deny" as const,
    pattern: "*.example.org",
    scope: { type: "global" as const },
    expires_at: null,
  };
  it("puts the whole rule, replaces the row with the answer and tells the badge", async () => {
    api.rules = [rule(1), rule(2)];
    const store = make();
    await store.refresh();
    const result = await store.update(2, edit);
    expect(result).toMatchObject({ ok: true, rule: { id: 2, effect: "deny" } });
    expect(api.calls).toContain("PUT /api/rules/{id}");
    expect(api.bodies.at(-1)).toEqual(edit);
    expect(store.rules.map((r) => [r.id, r.pattern, r.effect])).toEqual([
      [1, "h1.example.com", "allow"],
      [2, ".example.org", "deny"],
    ]);
    expect(changed).toBe(1);
  });
  it("hands back a 422 as a pattern error and a 404 in the server's words, then reads again", async () => {
    api.rules = [rule(1)];
    const store = make();
    await store.refresh();
    api.refuse = { status: 422, message: "pattern is a public suffix" };
    expect(await store.update(1, edit)).toEqual({
      ok: false,
      field: "pattern",
      message: "Pattern is a public suffix.",
    });
    expect(store.rules[0]?.effect).toBe("allow");
    expect(changed).toBe(0);
    const reads = api.calls.filter((c) => c === "GET /api/rules").length;
    expect(await store.update(9, edit)).toEqual({
      ok: false,
      field: "form",
      message: "Refused.",
    });
    await vi.waitFor(() =>
      expect(api.calls.filter((c) => c === "GET /api/rules")).toHaveLength(
        reads + 1,
      ),
    );
  });
  it("hands back any other refusal, and a stopped service, as a form error", async () => {
    api.rules = [rule(1)];
    const store = make();
    await store.refresh();
    api.refuse = { status: 500, message: "boom" };
    expect(await store.update(1, edit)).toMatchObject({
      field: "form",
      message: "Boom.",
    });
    api.down = true;
    expect(await store.update(1, edit)).toMatchObject({ field: "form" });
  });
});

describe("changing", () => {
  it("replaces a rule with its new expiry", async () => {
    api.rules = [rule(1), rule(2)];
    const store = make();
    await store.refresh();
    expect(await store.setExpiry(2, 99)).toEqual({ ok: true });
    expect(store.rules.find((r) => r.id === 2)?.expires_at).toBe(99);
    expect(api.bodies.at(-1)).toEqual({ expires_at: 99 });
  });
  it("drops a rule that is gone, and reports refusals and outages", async () => {
    api.rules = [rule(1)];
    const store = make();
    await store.refresh();
    expect(await store.setExpiry(7, 5)).toEqual({
      ok: false,
      message: "That rule is already gone.",
    });
    api.refuse = { status: 422, message: "expiry must be in the future" };
    expect(await store.setExpiry(1, 5)).toEqual({
      ok: false,
      message: "Expiry must be in the future.",
    });
    api.down = true;
    expect((await store.setExpiry(1, 5)).ok).toBe(false);
  });
  it("switches a rule on or off and keeps the rule's other fields", async () => {
    api.rules = [rule(1), rule(2)];
    const store = make();
    await store.refresh();
    expect(await store.setEnabled(2, false)).toEqual({ ok: true });
    expect(store.rules.find((r) => r.id === 2)?.enabled).toBe(false);
    expect(store.rules.find((r) => r.id === 1)?.enabled).toBe(true);
    expect(api.calls).toContain("PUT /api/rules/{id}/enabled");
    expect(api.bodies.at(-1)).toEqual({ enabled: false });
    expect(await store.setEnabled(2, true)).toEqual({ ok: true });
    expect(store.rules.find((r) => r.id === 2)?.enabled).toBe(true);
  });
  it("drops a rule that is gone when switching it, and reports refusals and outages", async () => {
    api.rules = [rule(1)];
    const store = make();
    await store.refresh();
    expect(await store.setEnabled(7, false)).toEqual({
      ok: false,
      message: "That rule is already gone.",
    });
    api.refuse = { status: 500, message: "could not save" };
    expect(await store.setEnabled(1, false)).toEqual({
      ok: false,
      message: "Could not save.",
    });
    expect(store.rules[0]?.enabled).toBe(true);
    api.down = true;
    expect((await store.setEnabled(1, false)).ok).toBe(false);
  });
  it("deletes, counts an already deleted rule as deleted, and reports failures", async () => {
    api.rules = [rule(1), rule(2)];
    const store = make();
    await store.refresh();
    expect(await store.remove(1)).toEqual({ ok: true });
    expect(store.rules.map((r) => r.id)).toEqual([2]);
    expect(await store.remove(1)).toEqual({ ok: true });
    api.refuse = { status: 500, message: "x" };
    expect((await store.remove(2)).ok).toBe(false);
    expect(store.rules).toHaveLength(1);
    api.down = true;
    expect((await store.remove(2)).ok).toBe(false);
  });
});

describe("staying current", () => {
  it("refetches on rules_changed and ignores other events", async () => {
    vi.useFakeTimers();
    api.rules = [rule(1)];
    const store = make();
    const stop = store.start();
    await vi.advanceTimersByTimeAsync(0);
    const before = api.calls.length;
    source.emit({ type: "oom_kill" });
    source.emit(null);
    await vi.advanceTimersByTimeAsync(0);
    expect(api.calls.length).toBe(before);
    api.rules = [rule(1), rule(2)];
    source.emit({ type: "rules_changed" });
    await vi.advanceTimersByTimeAsync(0);
    expect(store.rules).toHaveLength(2);
    stop();
  });
  it("refetches after a resync", async () => {
    vi.useFakeTimers();
    const store = make();
    const stop = store.start();
    await vi.advanceTimersByTimeAsync(0);
    api.rules = [rule(3)];
    source.resync();
    await vi.advanceTimersByTimeAsync(0);
    expect(store.rules.map((r) => r.id)).toEqual([3]);
    stop();
  });
  it("polls until it has seen a rule event, then only slowly, and stops when told", async () => {
    vi.useFakeTimers();
    const store = make(1000, 10_000);
    const stop = store.start();
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(3100);
    const polled = api.calls.length;
    expect(polled).toBeGreaterThanOrEqual(3);
    source.emit({ type: "rules_changed" });
    // The tick already waiting runs once more, and schedules the slow one.
    await vi.advanceTimersByTimeAsync(1000);
    const afterEvent = api.calls.length;
    await vi.advanceTimersByTimeAsync(5000);
    expect(api.calls.length).toBe(afterEvent);
    await vi.advanceTimersByTimeAsync(6000);
    expect(api.calls.length).toBeGreaterThan(afterEvent);
    stop();
    const stopped = api.calls.length;
    await vi.advanceTimersByTimeAsync(120_000);
    expect(api.calls.length).toBe(stopped);
    expect(source.listeners.size).toBe(0);
  });

  it("a poll still in flight when it is stopped schedules nothing more", async () => {
    vi.useFakeTimers();
    const store = make(1000, 10_000);
    const stop = store.start();
    await vi.advanceTimersByTimeAsync(0);
    let release!: () => void;
    const gate = new Promise<void>((resolve) => (release = resolve));
    const read = api.GET as (...args: unknown[]) => Promise<unknown>;
    api.GET = (async (...args: unknown[]) => {
      await gate;
      return read(...args);
    }) as never;
    await vi.advanceTimersByTimeAsync(1000);
    stop();
    release();
    await vi.advanceTimersByTimeAsync(0);
    const reads = api.calls.length;
    await vi.advanceTimersByTimeAsync(120_000);
    expect(api.calls.length).toBe(reads);
  });
});

describe("covered rules", () => {
  it("reads what a rule covers, and nothing when the read fails", async () => {
    const store = make();
    api.covers.set(7, [{ rule: rule(1), cover: "redundant" }]);
    expect((await store.covers(7))?.map((c) => [c.rule.id, c.cover])).toEqual([
      [1, "redundant"],
    ]);
    expect(api.calls).toContain("GET /api/rules/{id}/covers");
    api.down = true;
    expect(await store.covers(7)).toBeNull();
  });

  it("removes the chosen rules in calls of at most 64 and drops them from the list", async () => {
    api.rules = Array.from({ length: 70 }, (_, i) => rule(i + 1));
    const store = make();
    await store.refresh();
    const ids = api.rules.slice(0, 65).map((r) => r.id);
    expect(await store.absorb(70, ids)).toEqual({ ok: true });
    expect(api.bodies.map((b) => (b as { ids: number[] }).ids.length)).toEqual([
      64, 1,
    ]);
    expect(store.rules.map((r) => r.id)).toEqual([66, 67, 68, 69, 70]);
  });

  it("reports a refusal in sentence form and reads the rules again", async () => {
    api.rules = [rule(1), rule(2)];
    const store = make();
    await store.refresh();
    api.refuse = {
      status: 409,
      message: "rule 1 is not a rule this rule makes redundant",
    };
    const result = await store.absorb(2, [1]);
    expect(result).toEqual({
      ok: false,
      message: "Rule 1 is not a rule this rule makes redundant.",
    });
    expect(store.rules.map((r) => r.id)).toEqual([1, 2]);
  });

  it("says the service isn't answering when the removal can't be sent", async () => {
    api.rules = [rule(1), rule(2)];
    const store = make();
    await store.refresh();
    api.down = true;
    expect(await store.absorb(2, [1])).toEqual({
      ok: false,
      message: "Puddle's service isn't answering.",
    });
    expect(store.rules.map((r) => r.id)).toEqual([1, 2]);
  });
});
