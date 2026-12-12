// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SETTLE_MS } from "#lib/decision/settled.ts";
import { ask } from "#lib/testing/fake-ssh-agent.ts";
import { request } from "#lib/testing/fake-inbox.ts";
import RequestRow from "./RequestRow.svelte";
import ProxySignInAsks from "./ProxySignInAsks.svelte";
import SshAgentAsks from "./SshAgentAsks.svelte";

type Hook = { __PUDDLE_SETTLE_MS__?: number };
const LINE = /The list just moved/;

beforeEach(() => {
  // The real wait: the setup file sets 0 for every other test.
  (globalThis as Hook).__PUDDLE_SETTLE_MS__ = SETTLE_MS;
  vi.useFakeTimers({
    toFake: ["Date", "performance", "setTimeout", "clearTimeout"],
  });
  vi.setSystemTime(10_000);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  (globalThis as Hook).__PUDDLE_SETTLE_MS__ = 0;
});

describe("a click on a row that has not settled", () => {
  it("is refused on a request row: nothing is decided, one line says why, and the line goes away", async () => {
    const onDecide = vi.fn();
    render(RequestRow, {
      props: {
        row: { request: request(1), domain: "example.com" },
        now: 1_000_000,
        onDecide,
        onMore: vi.fn(),
        onFocusRow: vi.fn(),
      },
    } as never);
    await fireEvent.click(screen.getByRole("button", { name: /^Deny/ }));
    expect(onDecide).not.toHaveBeenCalled();
    expect(screen.getByRole("status")).toHaveTextContent(LINE);

    await vi.advanceTimersByTimeAsync(4000);
    expect(screen.queryByText(LINE)).toBeNull();

    // By then the row has stood still for longer than the wait.
    await fireEvent.click(screen.getByRole("button", { name: /^Deny/ }));
    expect(onDecide).toHaveBeenCalledTimes(1);
  });

  it("is refused on an SSH question, and counts once it has settled", async () => {
    const onAnswer = vi.fn();
    const first = ask(1);
    const { rerender } = render(SshAgentAsks, {
      props: { asks: [first], now: 10_000, onAnswer },
    } as never);
    await fireEvent.click(screen.getByRole("button", { name: /^Allow once/ }));
    expect(onAnswer).not.toHaveBeenCalled();
    expect(screen.getByRole("status")).toHaveTextContent(LINE);

    // A rerender with the same question keeps its row and its wait.
    await rerender({ asks: [first], now: 10_000, onAnswer } as never);
    await vi.advanceTimersByTimeAsync(SETTLE_MS);
    await fireEvent.click(screen.getByRole("button", { name: /^Allow once/ }));
    expect(onAnswer).toHaveBeenCalledWith(first, "once");
  });

  it("is refused on a proxy sign-in question, and counts once it has settled", async () => {
    const onAnswer = vi.fn();
    render(ProxySignInAsks, {
      props: { hosts: ["wpad-proxy.test"], onAnswer },
    } as never);
    const allow = screen.getByRole("button", {
      name: "Allow signing in to wpad-proxy.test",
    });
    await fireEvent.click(allow);
    expect(onAnswer).not.toHaveBeenCalled();
    expect(screen.getByRole("status")).toHaveTextContent(LINE);

    await vi.advanceTimersByTimeAsync(SETTLE_MS);
    await fireEvent.click(allow);
    expect(onAnswer).toHaveBeenCalledWith("wpad-proxy.test", true);
  });
});
