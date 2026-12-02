// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import LearnedHostsList from "./LearnedHostsList.svelte";

const h = vi.hoisted(() => ({
  hosts: [] as unknown[],
  reads: 0,
}));

vi.mock("#lib/api/client.ts", () => ({
  api: {
    GET: vi.fn(async () => {
      h.reads += 1;
      return {
        data: { hosts: h.hosts },
        response: { status: 200, ok: true },
      };
    }),
    PUT: vi.fn(),
    POST: vi.fn(),
    DELETE: vi.fn(),
  },
}));
vi.mock("#lib/stores/live.svelte.ts", () => ({
  live: { subscribe: () => () => {} },
}));

const START = Date.parse("2026-01-01T00:00:00Z");

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(START);
  h.reads = 0;
  h.hosts = [
    {
      host: "pinned.example",
      passed_through: true,
      expires_in_secs: 7_200,
      first_rejected_at: START,
      last_rejected_at: START,
      count: 3,
    },
  ];
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("LearnedHostsList", () => {
  it("counts the time left and the age down on a page left open", async () => {
    render(LearnedHostsList, { props: { id: "w1" } } as never);
    await vi.advanceTimersByTimeAsync(0);
    expect(screen.getByText(/in 2 hours/)).toBeInTheDocument();
    expect(screen.getByText(/first just now/)).toBeInTheDocument();
    await vi.advanceTimersByTimeAsync(3_600_000);
    expect(screen.getByText(/in 1 hour\b/)).toBeInTheDocument();
    expect(screen.getByText(/first 1 hour ago/)).toBeInTheDocument();
  });

  it("reads the list again when the time left of a host runs out", async () => {
    h.hosts = [{ ...(h.hosts[0] as object), expires_in_secs: 60 }];
    render(LearnedHostsList, { props: { id: "w1" } } as never);
    await vi.advanceTimersByTimeAsync(0);
    expect(h.reads).toBe(1);
    h.hosts = [
      {
        ...(h.hosts[0] as object),
        passed_through: false,
        expires_in_secs: null,
      },
    ];
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.reads).toBe(2);
    expect(screen.getByText(/ decrypted$/m)).toBeInTheDocument();
  });
});
