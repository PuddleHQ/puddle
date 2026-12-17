// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { createRawSnippet } from "svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import InfoTip from "./InfoTip.svelte";

afterEach(cleanup);

const children = createRawSnippet(() => ({
  render: () => `<p>Tools with their own trust store fail once per host.</p>`,
}));

describe("the info tip", () => {
  it("shows its note only when the (i) is pressed, and hides it on Escape", async () => {
    render(InfoTip, {
      props: { about: "Decrypt mode", children },
    } as never);
    expect(screen.queryByText(/own trust store/)).toBeNull();
    await fireEvent.click(
      screen.getByRole("button", { name: "About Decrypt mode" }),
    );
    const note = await screen.findByRole("dialog", {
      name: "About Decrypt mode",
    });
    expect(note.textContent?.trim()).toBe(
      "Tools with their own trust store fail once per host.",
    );
    await fireEvent.keyDown(note, { key: "Escape" });
    await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});
