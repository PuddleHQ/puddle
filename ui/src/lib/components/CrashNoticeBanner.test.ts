// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

const logs = vi.hoisted(() => ({ run: vi.fn() }));
vi.mock("#lib/settings/logs.ts", () => ({ exportLogBundle: logs.run }));

import { absoluteTime } from "#lib/format/relative-time.ts";
import CrashNoticeBanner from "./CrashNoticeBanner.svelte";

afterEach(() => {
  cleanup();
  logs.run.mockReset();
});

const AT = 1_700_000_000_123;

describe("CrashNoticeBanner", () => {
  it("says when Puddle closed unexpectedly and offers the log bundle", async () => {
    logs.run.mockResolvedValue({ ok: true, name: "l.tar.gz", bytes: 5 });
    render(CrashNoticeBanner, {
      props: {
        store: {
          notice: { kind: "crash", at_ms: AT, detail: null },
          dismiss: vi.fn(),
        },
      },
    });
    expect(screen.getByRole("status")).toHaveTextContent(
      `Puddle closed unexpectedly on ${absoluteTime(AT)}.`,
    );
    await fireEvent.click(
      screen.getByRole("button", { name: "Export log bundle" }),
    );
    expect(logs.run).toHaveBeenCalledOnce();
    expect(await screen.findByTestId("crash-notice-outcome")).toHaveTextContent(
      "Saved l.tar.gz to your downloads.",
    );
  });

  it("names the reason of a failed start and shows a failed export", async () => {
    logs.run.mockResolvedValue({ ok: false, reason: "The disk is full." });
    render(CrashNoticeBanner, {
      props: {
        store: {
          notice: {
            kind: "startup_error",
            at_ms: AT,
            detail: "the data folder is locked",
          },
          dismiss: vi.fn(),
        },
      },
    });
    expect(screen.getByRole("status")).toHaveTextContent(
      `Puddle could not start on ${absoluteTime(AT)}: the data folder is locked`,
    );
    await fireEvent.click(screen.getByTestId("crash-notice-export"));
    expect(await screen.findByTestId("crash-notice-outcome")).toHaveTextContent(
      "The log bundle could not be made: The disk is full.",
    );
  });

  it("dismisses through the store", async () => {
    const dismiss = vi.fn();
    render(CrashNoticeBanner, {
      props: {
        store: { notice: { kind: "crash", at_ms: AT, detail: null }, dismiss },
      },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(dismiss).toHaveBeenCalledOnce();
  });

  it("renders nothing without a notice", () => {
    render(CrashNoticeBanner, {
      props: { store: { notice: null, dismiss: vi.fn() } },
    });
    expect(screen.queryByRole("status")).toBeNull();
  });
});
