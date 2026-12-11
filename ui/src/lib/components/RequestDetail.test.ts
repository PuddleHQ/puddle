// SPDX-License-Identifier: AGPL-3.0-or-later
import { render } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import { request } from "#lib/testing/fake-inbox.ts";
import type { RequestsResult } from "#lib/stores/pending.svelte.ts";
import RequestDetail from "./RequestDetail.svelte";

describe("RequestDetail", () => {
  it("drops a read that finishes after the panel was closed", async () => {
    let finish: (result: RequestsResult) => void = () => {};
    const load = vi.fn(
      () =>
        new Promise<RequestsResult>((resolve) => {
          finish = resolve;
        }),
    );
    const { unmount } = render(RequestDetail, {
      row: { request: request(1), domain: "example.com" },
      now: 10_000,
      load,
    });
    expect(load).toHaveBeenCalledTimes(1);
    unmount();
    finish({ ok: true, list: { groups: [], more: 0 } });
    await Promise.resolve();
    await Promise.resolve();
    expect(document.body.textContent).toBe("");
  });
});
