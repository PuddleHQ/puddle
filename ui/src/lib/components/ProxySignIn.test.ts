// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

const held = vi.hoisted(() => ({ release: () => {} }));

vi.mock("#lib/api/client.ts", () => ({
  api: {
    GET: vi.fn(
      (path: string) =>
        new Promise((resolve) => {
          held.release = () =>
            resolve(
              path === "/api/proxy-sign-ins"
                ? {
                    data: { sign_ins: [] },
                    response: { status: 200, ok: true },
                  }
                : { data: null, response: { status: 200, ok: true } },
            );
        }),
    ),
    PUT: vi.fn(),
    DELETE: vi.fn(),
  },
}));

import ProxySignIn from "./ProxySignIn.svelte";

afterEach(cleanup);

describe("ProxySignIn", () => {
  it("says it is loading while the first read is out", async () => {
    render(ProxySignIn);
    expect(screen.getByText(/Loading the proxy sign-ins/)).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "Save proxy sign-in" }),
    ).toBeNull();
  });
});
