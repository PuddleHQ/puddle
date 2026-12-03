// SPDX-License-Identifier: AGPL-3.0-or-later
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { guarded, SETTLE_MS, settled } from "./settled.ts";

type Hook = { __PUDDLE_SETTLE_MS__?: number };

let top = 0;
let row: HTMLElement;
let refusals = 0;
let stop: () => void;

function drawRow(): void {
  row = document.createElement("li");
  row.getBoundingClientRect = () =>
    ({ left: 10, top, width: 100, height: 40 }) as DOMRect;
  document.body.append(row);
  refusals = 0;
  stop = guarded(row, { onRefuse: () => (refusals += 1) }).destroy;
}

beforeEach(() => {
  // The real wait: the setup file sets 0 for every other test.
  (globalThis as Hook).__PUDDLE_SETTLE_MS__ = SETTLE_MS;
  vi.useFakeTimers();
  vi.setSystemTime(10_000);
  top = 100;
  drawRow();
});

afterEach(() => {
  stop();
  row.remove();
  vi.useRealTimers();
  (globalThis as Hook).__PUDDLE_SETTLE_MS__ = 0;
});

describe("settled", () => {
  it("refuses a row drawn less than half a second ago, and says so", () => {
    vi.advanceTimersByTime(SETTLE_MS - 1);
    expect(settled(row)).toBe(false);
    expect(refusals).toBe(1);
  });

  it("accepts a row that has stood still for half a second", () => {
    vi.advanceTimersByTime(SETTLE_MS);
    expect(settled(row)).toBe(true);
    expect(refusals).toBe(0);
  });

  it("starts the wait again when the row moves on the page", () => {
    vi.advanceTimersByTime(2000);
    top = 140;
    expect(settled(row)).toBe(false);
    vi.advanceTimersByTime(SETTLE_MS);
    expect(settled(row)).toBe(true);
  });

  it("does not count scrolling as a move", () => {
    vi.advanceTimersByTime(2000);
    // Scrolled down 60 px: the row is 60 px higher on screen and in the same place on the page.
    Object.defineProperty(window, "scrollY", { value: 60, configurable: true });
    top = 40;
    try {
      expect(settled(row)).toBe(true);
    } finally {
      Object.defineProperty(window, "scrollY", {
        value: 0,
        configurable: true,
      });
    }
  });

  it("measures the wait on the monotonic clock, not the wall clock", () => {
    // A wall-clock step back must not refuse clicks, nor a step forward let a fresh row count.
    vi.setSystemTime(10_000 - 60_000);
    vi.advanceTimersByTime(SETTLE_MS);
    expect(settled(row)).toBe(true);
    drawRow();
    vi.setSystemTime(10_000 + 60_000);
    expect(settled(row)).toBe(false);
  });

  it("sees a move the page content made before the next click", async () => {
    vi.advanceTimersByTime(2000);
    top = 140;
    document.body.append(document.createElement("p"));
    // The mutation observer reports in a microtask, before any input event could run.
    await Promise.resolve();
    vi.advanceTimersByTime(SETTLE_MS);
    expect(settled(row)).toBe(true);
  });

  it("tells the newest onRefuse when the row's options change", () => {
    const action = guarded(row, { onRefuse: () => (refusals += 100) });
    action.update({ onRefuse: () => (refusals += 10) });
    expect(settled(row)).toBe(false);
    expect(refusals).toBe(10);
    action.destroy();
  });

  it("lets an element that was never guarded through", () => {
    expect(settled(document.createElement("div"))).toBe(true);
    expect(settled(null)).toBe(true);
  });
});
