// SPDX-License-Identifier: AGPL-3.0-or-later
// The colour hint names the text contrast only when the colour is one the picker can measure.
import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it } from "vitest";
import FillPicker from "./FillPicker.svelte";

afterEach(cleanup);

describe("FillPicker hint", () => {
  it("prints the contrast for a #rrggbb colour", () => {
    render(FillPicker, {
      props: { value: { kind: "solid", color: "#336699" } },
    } as never);
    expect(screen.getByText(/#336699, text contrast \d+\.\d:1/)).toBeTruthy();
  });

  it("prints only the colour when it is not #rrggbb", () => {
    render(FillPicker, {
      props: { value: { kind: "solid", color: "teal" } },
    } as never);
    const hint = screen.getByText("teal");
    expect(hint.textContent?.trim()).toBe("teal");
  });
});
