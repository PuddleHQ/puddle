// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { RepositoryHost } from "#lib/workspaces/hosts.ts";
import RepositoryHostsNotice from "./RepositoryHostsNotice.svelte";

afterEach(cleanup);

const host = (
  name: string,
  state: RepositoryHost["state"],
  blocked_by: string | null = null,
): RepositoryHost => ({ host: name, state, blocked_by });

function show(hosts: RepositoryHost[] | null, urls: string[]) {
  const check = vi.fn(async () => hosts);
  render(RepositoryHostsNotice, { props: { urls, check, delay: 0 } } as never);
  return check;
}

describe("RepositoryHostsNotice", () => {
  it("names the new hosts the create will allow", async () => {
    const check = show(
      [host("github.com", "new"), host("dev.azure.com", "allowed")],
      ["https://github.com/acme/web.git", "  "],
    );
    const box = await screen.findByTestId("hosts-new");
    expect(box).toHaveTextContent("allows github.com for this workspace");
    expect(check).toHaveBeenCalledWith(
      ["https://github.com/acme/web.git"],
      undefined,
    );
  });

  it("shows the blocking rule as an error", async () => {
    show(
      [
        host(
          "github.com",
          "blocked",
          "github.com is blocked by a deny rule (3).",
        ),
      ],
      ["https://github.com/acme/web.git"],
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "github.com is blocked by a deny rule (3).",
    );
  });

  it("asks 120 ms after the typing stops and says it is checking until the answer", async () => {
    vi.useFakeTimers();
    try {
      let answer: (h: RepositoryHost[]) => void = () => undefined;
      const check = vi.fn(
        () => new Promise<RepositoryHost[]>((r) => (answer = r)),
      );
      render(RepositoryHostsNotice, {
        props: { urls: ["https://github.com/acme/web.git"], check },
      } as never);
      await vi.advanceTimersByTimeAsync(0);
      expect(screen.getByTestId("hosts-pending")).toBeInTheDocument();
      await vi.advanceTimersByTimeAsync(119);
      expect(check).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(1);
      expect(check).toHaveBeenCalledTimes(1);
      answer([host("github.com", "new")]);
      await vi.advanceTimersByTimeAsync(0);
      expect(screen.queryByTestId("hosts-pending")).toBeNull();
      expect(screen.getByTestId("hosts-new")).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("says nothing without an address or when the service cannot answer", async () => {
    const none = show([host("github.com", "new")], ["", "ssh://x"]);
    await new Promise((r) => setTimeout(r, 20));
    expect(none).not.toHaveBeenCalled();
    cleanup();
    const down = show(null, ["https://github.com/acme/web.git"]);
    await vi.waitFor(() => expect(down).toHaveBeenCalled());
    expect(screen.queryByTestId("hosts-new")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("keeps the blocked box when a later check throws", async () => {
    vi.useFakeTimers();
    try {
      const check = vi
        .fn<() => Promise<RepositoryHost[]>>()
        .mockResolvedValueOnce([host("github.com", "blocked", "Blocked.")])
        .mockRejectedValueOnce(new Error("network"));
      const { rerender } = render(RepositoryHostsNotice, {
        props: { urls: ["https://github.com/acme/web.git"], check, delay: 10 },
      } as never);
      await vi.advanceTimersByTimeAsync(10);
      expect(screen.getByTestId("hosts-blocked")).toBeInTheDocument();
      await rerender({ urls: ["https://github.com/acme/other.git"] });
      await vi.advanceTimersByTimeAsync(10);
      expect(check).toHaveBeenCalledTimes(2);
      expect(screen.getByTestId("hosts-blocked")).toBeInTheDocument();
      expect(screen.queryByTestId("hosts-pending")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});
