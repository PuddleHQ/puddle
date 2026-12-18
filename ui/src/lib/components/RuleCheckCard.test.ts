// SPDX-License-Identifier: AGPL-3.0-or-later
import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import { chooseWorkspace } from "#lib/testing/choose-workspace.ts";
import type { CheckResult, RunCheck } from "#lib/rules/check.ts";
import RuleCheckCard from "./RuleCheckCard.svelte";

const allowed: CheckResult = {
  ok: true,
  check: {
    host: "api.github.com",
    port: null,
    verdict: "allowed",
    decided_by: {
      rule_id: 4,
      pattern: "*.github.com",
      pattern_kind: "suffix",
      set: null,
    },
    blocked_by: null,
  },
};

async function fill(address: string) {
  await fireEvent.input(screen.getByLabelText("Address"), {
    target: { value: address },
  });
  await chooseWorkspace(screen.getByLabelText("Asked from"), "g07jxx5q");
}

describe("the Would this be allowed check", () => {
  it("waits for an address and a workspace before it can be pressed", async () => {
    render(RuleCheckCard, { run: vi.fn() as never });
    const button = screen.getByRole("button", { name: "Check" });
    expect(button).toBeDisabled();
    await fireEvent.input(screen.getByLabelText("Address"), {
      target: { value: "a.com" },
    });
    expect(button).toBeDisabled();
    await chooseWorkspace(screen.getByLabelText("Asked from"), "g07jxx5q");
    expect(button).toBeEnabled();
  });

  it("asks with the address and the workspace and shows the answer in a status line", async () => {
    const run = vi.fn<RunCheck>().mockResolvedValue(allowed);
    render(RuleCheckCard, { run });
    await fill("https://api.github.com/x");
    await fireEvent.click(screen.getByRole("button", { name: "Check" }));
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "Allowed: api.github.com is let through by your rule *.github.com.",
      ),
    );
    expect(run).toHaveBeenCalledWith("https://api.github.com/x", "g07jxx5q");
  });

  it("shows a refusal in words and clears the old answer while it asks", async () => {
    let finish: (r: CheckResult) => void = () => {};
    const run = vi
      .fn<RunCheck>()
      .mockResolvedValueOnce(allowed)
      .mockReturnValueOnce(new Promise((resolve) => (finish = resolve)));
    render(RuleCheckCard, { run });
    await fill("api.github.com");
    const button = screen.getByRole("button", { name: "Check" });
    await fireEvent.click(button);
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent("Allowed"),
    );
    await fireEvent.click(button);
    expect(screen.getByRole("status")).toHaveTextContent("");
    expect(button).toBeDisabled();
    finish({ ok: false, message: "Enter a URL or a host." });
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "Enter a URL or a host.",
      ),
    );
    expect(button).toBeEnabled();
  });
});
