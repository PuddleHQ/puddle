// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it, vi } from "vitest";
import type { LiveListener, LiveSource } from "./live.svelte.ts";
import { ImageDownload } from "./image-download.svelte.ts";
import { stubApi } from "#lib/testing/stub-api.ts";

const download = (over: Record<string, unknown> = {}) => ({
  state: "idle",
  bytes_done: null,
  bytes_total: null,
  reason: null,
  ...over,
});

function rig(
  replies: { GET?: unknown; POST?: unknown; DELETE?: unknown } = {},
) {
  const answer = (r: unknown) => vi.fn(async () => r ?? { data: download() });
  const api = {
    GET: answer(replies.GET),
    POST: answer(replies.POST),
    DELETE: answer(replies.DELETE),
  };
  let listener: LiveListener = {};
  const source: LiveSource = {
    subscribe(l) {
      listener = l;
      return () => (listener = {});
    },
  };
  const store = new ImageDownload(stubApi(api), source);
  return { api, store, hear: () => listener };
}

describe("ImageDownload", () => {
  it("asks for nothing to be downloaded until begin is called", async () => {
    const { api, store } = rig();
    store.start();
    await vi.waitFor(() => expect(api.GET).toHaveBeenCalled());
    expect(api.POST).not.toHaveBeenCalled();
    expect(store.running).toBe(false);
  });

  it("begin posts and shows what the host answers; the share floors to a whole percent", async () => {
    const { api, store } = rig({
      POST: {
        data: download({
          state: "downloading",
          bytes_done: 1,
          bytes_total: 3,
        }),
      },
    });
    await store.begin();
    expect(api.POST).toHaveBeenCalledWith("/api/image-download");
    expect(store.running).toBe(true);
    expect(store.share).toBe(33);
  });

  it("has no share while the total is not known", async () => {
    const { store, hear } = rig();
    store.start();
    hear().event?.({
      type: "image_download_changed",
      download: download({ state: "downloading", bytes_done: 5 }),
    });
    expect(store.running).toBe(true);
    expect(store.share).toBeNull();
  });

  it("follows the events and ignores other events and malformed ones", () => {
    const { store, hear } = rig();
    store.start();
    hear().event?.({ type: "rules_changed" });
    hear().event?.({ type: "image_download_changed", download: null });
    hear().event?.(null);
    expect(store.download.state).toBe("idle");
    hear().event?.({
      type: "image_download_changed",
      download: download({ state: "unpacking", bytes_done: 2, bytes_total: 2 }),
    });
    expect(store.running).toBe(true);
    expect(store.share).toBe(100);
    hear().event?.({
      type: "image_download_changed",
      download: download({ state: "ready" }),
    });
    expect(store.running).toBe(false);
  });

  it("keeps what an event said when the answer that was asked before it arrives late", async () => {
    let answer: (v: unknown) => void = () => {};
    const { store, hear } = rig({
      POST: new Promise((resolve) => (answer = resolve)),
    });
    store.start();
    const post = store.begin();
    hear().event?.({
      type: "image_download_changed",
      download: download({ state: "ready" }),
    });
    answer({ data: download({ state: "downloading", bytes_done: 0 }) });
    await post;
    expect(store.download.state).toBe("ready");
  });

  it("reads again after missed events", async () => {
    const { api, store, hear } = rig();
    store.start();
    await vi.waitFor(() => expect(api.GET).toHaveBeenCalledTimes(1));
    hear().resync?.();
    await vi.waitFor(() => expect(api.GET).toHaveBeenCalledTimes(2));
  });

  it("cancel sends DELETE and keeps the host's answer", async () => {
    const { api, store } = rig({
      DELETE: { data: download({ state: "idle" }) },
    });
    await store.cancel();
    expect(api.DELETE).toHaveBeenCalledWith("/api/image-download");
    expect(store.download.state).toBe("idle");
  });

  it("says so when the host does not answer or refuses", async () => {
    const { api, store } = rig();
    api.POST.mockRejectedValueOnce(new Error("down"));
    await store.begin();
    expect(store.problem).toMatch(/did not answer/);
    api.POST.mockResolvedValueOnce({
      error: { message: "no" },
      response: { status: 500 },
    } as never);
    await store.begin();
    expect(store.problem).not.toBeNull();
    api.POST.mockResolvedValueOnce({ data: download() } as never);
    await store.begin();
    expect(store.problem).toBeNull();
  });

  it("keeps what it had when a read fails", async () => {
    const { api, store } = rig({
      GET: { data: download({ state: "ready" }) },
    });
    await store.load();
    api.GET.mockRejectedValueOnce(new Error("down"));
    await store.load();
    expect(store.download.state).toBe("ready");
  });
});
