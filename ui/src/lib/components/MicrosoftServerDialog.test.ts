// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import MicrosoftServerDialog from "./MicrosoftServerDialog.svelte";
import { MS_POPUP } from "#lib/settings/model.ts";

afterEach(cleanup);

describe("the Microsoft server dialog", () => {
  it("keeps Decline disabled and ignores Escape while Accept is running", async () => {
    render(MicrosoftServerDialog, {
      open: true,
      busy: true,
      onAccept: vi.fn(),
    } as never);
    const dialog = await screen.findByRole("dialog");
    expect(
      screen.getByRole("button", { name: MS_POPUP.decline }),
    ).toBeDisabled();
    await fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });
});
