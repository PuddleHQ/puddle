// SPDX-License-Identifier: AGPL-3.0-or-later
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubApi } from "#lib/testing/stub-api.ts";
import {
  WorkspaceUsageStore,
  type WorkspaceUsage,
} from "./workspace-usage.svelte.ts";

const sample: WorkspaceUsage = {
  running: true,
  cpus: 2,
  cpu_percent: 10,
  memory: { used_mib: 100, total_mib: 1000 },
  root_disk: null,
};

let answer: { data?: WorkspaceUsage } | Error;
let calls: string[];
const make = () =>
  new WorkspaceUsageStore(
    stubApi<"GET">({
      GET: async (
        _path: string,
        init: { params: { path: { id: string } } },
      ) => {
        calls.push(init.params.path.id);
        if (answer instanceof Error) throw answer;
        return answer;
      },
    }),
    1000,
  );

const hidden = (value: boolean) =>
  Object.defineProperty(document, "hidden", { value, configurable: true });

beforeEach(() => {
  vi.useFakeTimers();
  answer = { data: sample };
  calls = [];
  hidden(false);
});
afterEach(() => {
  vi.useRealTimers();
  hidden(false);
});

describe("WorkspaceUsageStore", () => {
  it("reads once and keeps the answer", async () => {
    const store = make();
    await store.load("w-a");
    expect(store.usage).toEqual(sample);
    expect(store.failed).toBe(false);
  });

  it("keeps the last answer and flags a failed read", async () => {
    const store = make();
    await store.load("w-a");
    answer = {};
    await store.load("w-a");
    expect(store.failed).toBe(true);
    expect(store.usage).toEqual(sample);
    answer = new Error("down");
    await store.load("w-a");
    expect(store.failed).toBe(true);
  });

  it("polls while live and visible, and stops when told to", async () => {
    const store = make();
    const stop = store.watch("w-a", true);
    await vi.advanceTimersByTimeAsync(3000);
    expect(calls).toEqual(["w-a", "w-a", "w-a", "w-a"]);
    stop();
    await vi.advanceTimersByTimeAsync(5000);
    expect(calls).toHaveLength(4);
  });

  it("skips the ticks of a hidden tab and reads when it comes back", async () => {
    const store = make();
    const stop = store.watch("w-a", true);
    await vi.advanceTimersByTimeAsync(0);
    hidden(true);
    await vi.advanceTimersByTimeAsync(5000);
    expect(calls).toHaveLength(1);
    hidden(false);
    document.dispatchEvent(new Event("visibilitychange"));
    await vi.advanceTimersByTimeAsync(0);
    expect(calls).toHaveLength(2);
    stop();
  });

  it("reads a workspace that is not live once and forgets the old figures", async () => {
    const store = make();
    await store.load("w-a");
    const stop = store.watch("w-b", false);
    expect(store.usage).toBeNull();
    await vi.advanceTimersByTimeAsync(5000);
    expect(calls).toEqual(["w-a", "w-b"]);
    stop();
  });

  it("never lets a slow answer overwrite a newer one", async () => {
    let release: (() => void) | undefined;
    const slow = new WorkspaceUsageStore(
      stubApi<"GET">({
        GET: async (_p: string, init: { params: { path: { id: string } } }) => {
          if (init.params.path.id === "slow") {
            await new Promise<void>((r) => (release = r));
            return { data: { ...sample, cpus: 9 } };
          }
          return { data: sample };
        },
      }),
    );
    const first = slow.load("slow");
    await slow.load("fast");
    release?.();
    await first;
    expect(slow.usage?.cpus).toBe(2);
  });
});
