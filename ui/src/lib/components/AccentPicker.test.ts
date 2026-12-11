// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import AccentPicker from "./AccentPicker.svelte";

afterEach(cleanup);

describe("AccentPicker", () => {
  it("offers None and the eight colours by name, with the current one checked", () => {
    render(AccentPicker, { props: { value: "teal", onchange: vi.fn() } });
    const group = screen.getByRole("radiogroup", { name: "Colour" });
    expect(group).toBeInTheDocument();
    expect(screen.getAllByRole("radio")).toHaveLength(9);
    expect(screen.getByRole("radio", { name: "Teal" })).toBeChecked();
    expect(screen.getByRole("radio", { name: "None" })).not.toBeChecked();
  });

  it("checks None when no colour is set", () => {
    render(AccentPicker, { props: { value: null, onchange: vi.fn() } });
    expect(screen.getByRole("radio", { name: "None" })).toBeChecked();
  });

  it("reports the colour picked, and null for None", async () => {
    const onchange = vi.fn();
    render(AccentPicker, {
      props: { value: null, label: "Workspace colour", onchange },
    });
    await fireEvent.click(screen.getByRole("radio", { name: "Purple" }));
    expect(onchange).toHaveBeenLastCalledWith("purple");
    cleanup();
    render(AccentPicker, { props: { value: "blue", onchange } });
    await fireEvent.click(screen.getByRole("radio", { name: "None" }));
    expect(onchange).toHaveBeenLastCalledWith(null);
  });

  it("disables every choice while disabled", () => {
    render(AccentPicker, {
      props: { value: null, disabled: true, onchange: vi.fn() },
    });
    for (const radio of screen.getAllByRole("radio"))
      expect(radio).toBeDisabled();
  });
});
