// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { FakeSettings } from "#lib/testing/fake-settings.ts";
import { AuditRetentionStore } from "./audit-retention.svelte.ts";
import { stubApi } from "#lib/testing/stub-api.ts";

function fresh() {
  const api = new FakeSettings();
  return { api, store: new AuditRetentionStore(stubApi(api)) };
}

describe("the audit retention store", () => {
  it("reads the size", async () => {
    const { api, store } = fresh();
    expect(store.status).toBe("loading");
    await store.load();
    expect(store.status).toBe("ready");
    expect(store.size).toEqual(api.auditSize);
    expect(api.calls).toEqual(["GET /api/audit/retention"]);
  });

  it("fails with the reason when the read is refused or the service is down", async () => {
    const { api, store } = fresh();
    api.refuse.set("GET /api/audit/retention", {
      status: 403,
      error: "forbidden",
      message: "only the owner may do that",
    });
    await store.load();
    expect(store.status).toBe("failed");
    expect(store.reason).toBe("Only the owner may do that.");
    api.down = true;
    await store.load();
    expect(store.reason).toBe("Puddle's service isn't answering.");
  });

  it("saves the days and shows the numbers the answer carries", async () => {
    const { api, store } = fresh();
    await store.load();
    expect(await store.save(30)).toEqual({ ok: true });
    expect(api.bodies).toEqual([{ days: 30 }]);
    expect(store.size?.retention_days).toBe(30);
  });

  it("returns the server's refusal in its words and keeps the old days", async () => {
    const { api, store } = fresh();
    await store.load();
    api.refuse.set("PUT /api/audit/retention", {
      status: 422,
      error: "invalid",
      message: "the log is kept for 1 to 3650 days (0 given)",
    });
    expect(await store.save(0)).toEqual({
      ok: false,
      message: "The log is kept for 1 to 3650 days (0 given).",
    });
    expect(store.size?.retention_days).toBe(90);
  });

  it("says the service is down when a save does not arrive", async () => {
    const { api, store } = fresh();
    await store.load();
    api.down = true;
    expect(await store.save(30)).toEqual({
      ok: false,
      message: "Puddle's service isn't answering.",
    });
  });

  it("ignores an older read that answers after a newer one", async () => {
    const { store } = fresh();
    const first = store.load();
    await store.load();
    const size = store.size;
    await first;
    expect(store.size).toBe(size);
  });

  it("ignores an older read that fails after a newer one answered", async () => {
    let release: () => void = () => undefined;
    let calls = 0;
    const store = new AuditRetentionStore(
      stubApi({
        GET: async () => {
          calls += 1;
          if (calls === 1) {
            await new Promise<void>((resolve) => (release = resolve));
            throw new TypeError("late failure");
          }
          return {
            data: new FakeSettings().auditSize,
            response: { ok: true, status: 200 },
          };
        },
        PUT: async () => ({ response: { ok: false, status: 500 } }),
      }),
    );
    const first = store.load();
    await store.load();
    release();
    await first;
    expect(store.status).toBe("ready");
    expect(store.reason).toBeNull();
  });

  it("names a refusal that came without a message, and keeps a newer read's numbers over an older save", async () => {
    const answer = new FakeSettings().auditSize;
    let release: () => void = () => undefined;
    const store = new AuditRetentionStore(
      stubApi({
        GET: async () => ({
          data: answer,
          response: { ok: true, status: 200 },
        }),
        PUT: async (_path: string, init: { body: { days: number } }) => {
          if (init.body.days === 0) {
            return { response: { ok: false, status: 500 } };
          }
          await new Promise<void>((resolve) => (release = resolve));
          return {
            data: { ...answer, retention_days: init.body.days },
            response: { ok: true, status: 200 },
          };
        },
      }),
    );
    expect(await store.save(0)).toEqual({
      ok: false,
      message: "Puddle refused that.",
    });
    const slow = store.save(7);
    await store.load();
    release();
    expect(await slow).toEqual({ ok: true });
    expect(store.size?.retention_days).toBe(90);
  });
});

describe("a failed save while a read is out", () => {
  it("leaves the read to finish instead of stranding the card on its spinner", async () => {
    let answerGet!: (v: unknown) => void;
    const size = { retention_days: 90 };
    const api = {
      GET: () => new Promise((resolve) => (answerGet = resolve)),
      PUT: async () => ({
        error: { message: "no" },
        response: { status: 422 },
      }),
    };
    const store = new AuditRetentionStore(stubApi(api));
    const reading = store.load();
    expect(await store.save(0)).toEqual({ ok: false, message: "No." });
    answerGet({ data: size, response: { status: 200 } });
    await reading;
    expect(store.status).toBe("ready");
    expect(store.size).toEqual(size);
  });
});

describe("a save while a read is out", () => {
  it("keeps the saved numbers over a read begun before the save that answers after it", async () => {
    let answerGet!: (v: unknown) => void;
    const store = new AuditRetentionStore(
      stubApi({
        GET: () => new Promise((r) => (answerGet = r)),
        PUT: async () => ({
          data: { retention_days: 7 },
          response: { status: 200 },
        }),
      }),
    );
    const reading = store.load();
    expect(await store.save(7)).toEqual({ ok: true });
    answerGet({ data: { retention_days: 90 }, response: { status: 200 } });
    await reading;
    expect(store.size).toEqual({ retention_days: 7 });
  });
});
