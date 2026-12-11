// SPDX-License-Identifier: AGPL-3.0-or-later
import { beforeEach, describe, expect, it } from "vitest";
import { FakeAudit, connection } from "#lib/testing/fake-audit.ts";
import { FakeSource } from "#lib/testing/fake-inbox.ts";
import { settle } from "#lib/testing/settle.ts";
import { stubApi } from "#lib/testing/stub-api.ts";
import { RefusedStore } from "./refused.svelte.ts";

const NOW = 10_000_000;
let api: FakeAudit;
let source: FakeSource;

const refusal = (id: number, over: Parameters<typeof connection>[1]) =>
  connection(id, { decision: "blocked", ...over });

function make() {
  return new RefusedStore({ api: stubApi(api), source, now: () => NOW });
}

beforeEach(() => {
  api = new FakeAudit();
  source = new FakeSource();
});

describe("the refused destinations of a workspace", () => {
  it("asks the audit log for each reason in the last hour, for that workspace", async () => {
    const store = make();
    store.start("demo");
    await settle();
    expect(api.queries).toEqual([
      {
        workspace: "demo",
        type: "connection",
        outcome: "blocked",
        q: "udp_unsupported",
        from: NOW - 3_600_000,
        limit: 500,
      },
      {
        workspace: "demo",
        type: "connection",
        outcome: "blocked",
        q: "ipv6_unsupported",
        from: NOW - 3_600_000,
        limit: 500,
      },
    ]);
    expect(store.destinations).toEqual([]);
  });

  it("lists a UDP and an IPv6 destination, and leaves out older and other records", async () => {
    api.entries.push(
      refusal(1, {
        host: "192.0.2.9",
        port: 9999,
        reason: "udp_unsupported",
        ts: NOW - 60_000,
      }),
      refusal(2, {
        host: "2001:db8::9",
        port: 443,
        reason: "ipv6_unsupported",
        ts: NOW - 30_000,
      }),
      refusal(3, {
        host: "192.0.2.10",
        port: 123,
        reason: "udp_unsupported",
        ts: NOW - 7_200_000,
      }),
      refusal(4, {
        host: "192.0.2.11",
        port: 1,
        reason: "udp_unsupported",
        workspace_id: "other",
        ts: NOW - 1000,
      }),
    );
    const store = make();
    store.start("demo");
    await settle();
    expect(store.destinations).toEqual([
      {
        reason: "ipv6_unsupported",
        destination: "[2001:db8::9]:443",
        count: 1,
        lastSeen: NOW - 30_000,
      },
      {
        reason: "udp_unsupported",
        destination: "192.0.2.9:9999",
        count: 1,
        lastSeen: NOW - 60_000,
      },
    ]);
    expect(store.failed).toBe(false);
  });

  it("reads again on an audit event and keeps the last list when a read fails", async () => {
    const store = make();
    store.start("demo");
    await settle();
    api.entries.push(
      refusal(1, {
        host: "192.0.2.9",
        port: 9999,
        reason: "udp_unsupported",
        ts: NOW - 1000,
      }),
    );
    source.emit({ type: "audit_appended", id: 1 });
    await settle();
    expect(store.destinations.map((d) => d.destination)).toEqual([
      "192.0.2.9:9999",
    ]);
    api.failNext = 500;
    source.resync();
    await settle();
    expect(store.failed).toBe(true);
    expect(store.destinations.map((d) => d.destination)).toEqual([
      "192.0.2.9:9999",
    ]);
  });

  it("shares one run between overlapping reads and follows with one more", async () => {
    let release = (): void => {};
    api.gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const store = make();
    store.start("demo");
    void store.refresh();
    void store.refresh();
    api.gate = null;
    release();
    await settle();
    // The first run read two reasons, and the overlapping calls caused one more run of two.
    expect(api.queries.map((q) => q.q)).toEqual([
      "udp_unsupported",
      "ipv6_unsupported",
      "udp_unsupported",
      "ipv6_unsupported",
    ]);
  });

  it("reports a service that does not answer", async () => {
    api.down = true;
    const store = make();
    store.start("demo");
    await settle();
    expect(store.failed).toBe(true);
    expect(store.destinations).toEqual([]);
  });

  it("drops an answer that arrives after the list moved to another workspace", async () => {
    api.entries.push(
      refusal(1, {
        host: "192.0.2.9",
        port: 9999,
        reason: "udp_unsupported",
        ts: NOW - 1000,
      }),
    );
    let release = (): void => {};
    api.gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const store = make();
    store.start("demo");
    store.start("other");
    api.gate = null;
    release();
    await settle();
    expect(store.destinations).toEqual([]);
    expect(store.failed).toBe(false);
  });
});
