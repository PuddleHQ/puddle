// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import RuleSetDialog from "./RuleSetDialog.svelte";

afterEach(cleanup);

describe("the rule set dialog while a request is out", () => {
  it("keeps Cancel disabled until the answer comes", async () => {
    let answer: (problem: string | null) => void = () => {};
    const onSubmit = vi.fn(
      () => new Promise<string | null>((resolve) => (answer = resolve)),
    );
    render(RuleSetDialog, {
      props: { open: true, mode: "create", onSubmit },
    } as never);
    await screen.findByRole("dialog", { name: "New rule set" });
    await fireEvent.input(screen.getByLabelText("Name"), {
      target: { value: "Work" },
    });
    await fireEvent.click(
      screen.getByRole("button", { name: "Make rule set" }),
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled(),
    );
    answer(null);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});
