// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import ExpiryDialog from "./ExpiryDialog.svelte";

afterEach(cleanup);

describe("the Change expiry dialog", () => {
  it("saves nothing and stays open when there is no rule to change", async () => {
    const onSave = vi.fn(async () => null);
    render(ExpiryDialog, {
      props: { open: true, rule: null, now: () => 0, onSave },
    } as never);
    await screen.findByRole("dialog", { name: "Change expiry" });
    await fireEvent.change(screen.getByLabelText("Ends"), {
      target: { value: "0" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(onSave).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("keeps Cancel disabled and the dialog open while the change is saving", async () => {
    const onSave = vi.fn(() => new Promise<string | null>(() => {}));
    const rule = {
      effect: "allow",
      scope: { type: "set" },
      expires_at: null,
    } as never;
    render(ExpiryDialog, {
      props: { open: true, rule, now: () => 0, onSave },
    } as never);
    const dialog = await screen.findByRole("dialog", { name: "Change expiry" });
    await fireEvent.change(screen.getByLabelText("Ends"), {
      target: { value: "0" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(onSave).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled();
    await fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });
});
