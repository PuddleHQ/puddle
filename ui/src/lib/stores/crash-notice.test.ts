// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it, vi } from "vitest";
import {
  CrashNoticeStore,
  crashNoticeText,
  type CrashNotice,
} from "./crash-notice.svelte.ts";

const crash: CrashNotice = {
  kind: "crash",
  at_ms: 1_700_000_000_123,
  detail: null,
};

function store(get: () => Promise<unknown>) {
  const post = vi.fn(async () => ({ response: { status: 204 } }));
  const s = new CrashNoticeStore({
    GET: get,
    POST: post,
  } as unknown as ConstructorParameters<typeof CrashNoticeStore>[0]);
  return { s, post };
}

describe("crashNoticeText", () => {
  it("says a crash closed Puddle on the date", () => {
    expect(crashNoticeText(crash, "14 Nov 2023")).toBe(
      "Puddle closed unexpectedly on 14 Nov 2023.",
    );
  });
  it("says a failed start with the first line of its reason", () => {
    expect(
      crashNoticeText(
        {
          kind: "startup_error",
          at_ms: 1,
          detail: "the data folder is locked",
        },
        "14 Nov 2023",
      ),
    ).toBe("Puddle could not start on 14 Nov 2023: the data folder is locked");
  });
  it("leaves the colon out when the failed start has no reason line", () => {
    expect(
      crashNoticeText({ kind: "startup_error", at_ms: 1, detail: null }, "x"),
    ).toBe("Puddle could not start on x.");
  });
});

describe("CrashNoticeStore", () => {
  it("asks once per window and keeps the notice", async () => {
    const get = vi.fn(async () => ({ data: { notice: crash } }));
    const { s } = store(get);
    await s.check();
    await s.check();
    expect(get).toHaveBeenCalledOnce();
    expect(s.notice).toEqual(crash);
  });

  it("shows nothing when the service has none, refuses or does not answer", async () => {
    const none = store(async () => ({ data: { notice: null } }));
    await none.s.check();
    expect(none.s.notice).toBeNull();
    const refused = store(async () => ({ error: { message: "no" } }));
    await refused.s.check();
    expect(refused.s.notice).toBeNull();
    const down = store(async () => {
      throw new Error("offline");
    });
    await down.s.check();
    expect(down.s.notice).toBeNull();
  });

  it("records the dismissed notice's time and hides it", async () => {
    const { s, post } = store(async () => ({ data: { notice: crash } }));
    await s.check();
    await s.dismiss();
    expect(s.notice).toBeNull();
    expect(post).toHaveBeenCalledExactlyOnceWith("/api/crash-notice/dismiss", {
      body: { at_ms: 1_700_000_000_123 },
    });
    await s.dismiss();
    expect(post).toHaveBeenCalledOnce();
  });

  it("hides the notice even when the record cannot be sent", async () => {
    const { s, post } = store(async () => ({ data: { notice: crash } }));
    post.mockRejectedValue(new Error("offline"));
    await s.check();
    await s.dismiss();
    expect(s.notice).toBeNull();
  });
});
