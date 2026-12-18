// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TerminalSession } from "#lib/terminal/session.svelte.ts";
import { terminalFontSize } from "#lib/terminal/font-size.svelte.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";
import { FakeScreen } from "#lib/testing/fake-terminal.ts";
import TerminalView from "./TerminalView.svelte";

let schemeListeners: (() => void)[] = [];
beforeEach(() => {
  schemeListeners = [];
  vi.stubGlobal("matchMedia", () => ({
    matches: false,
    addEventListener: (_: string, l: () => void) => schemeListeners.push(l),
    removeEventListener: (_: string, l: () => void) => {
      schemeListeners = schemeListeners.filter((x) => x !== l);
    },
  }));
});
afterEach(() => {
  vi.unstubAllGlobals();
  cleanup();
});

function make(
  over: Partial<Parameters<typeof render<typeof TerminalView>>[1]> = {},
) {
  const fake = new FakeScreen();
  const session = new TerminalSession("w", 2, fake);
  const props = {
    session,
    workspaceName: "web",
    onReady: vi.fn(),
    onLeave: vi.fn(),
    ...over,
  };
  const view = render(TerminalView, props as never);
  return { fake, session, props, view };
}

describe("TerminalView", () => {
  it("mounts the emulator, labels it and reports its size once", () => {
    const { fake, props } = make();
    expect(fake.mounted).toBe(
      screen.getByRole("group", { name: "Terminal 2, web" }),
    );
    expect(fake.labelled).toBe("Terminal 2, web");
    expect(fake.looks).toBe(1);
    expect(props.onReady).toHaveBeenCalledWith({ cols: 80, rows: 24 });
    expect(fake.focused).toBe(0);
  });

  it("does not report a size for a session that already runs, and focuses a new one on request", () => {
    const fake = new FakeScreen();
    const session = new TerminalSession("w", 1, fake);
    session.state = "live";
    const onReady = vi.fn();
    render(TerminalView, {
      session,
      workspaceName: "web",
      focusOnOpen: true,
      screenReader: true,
      onReady,
      onLeave: () => {},
    });
    expect(onReady).not.toHaveBeenCalled();
    expect(fake.focused).toBe(1);
    expect(fake.reader).toBe(true);
  });

  it("follows the theme: a change on the root element or of the colour scheme applies the look again", async () => {
    const { fake } = make();
    document.documentElement.setAttribute("data-theme", "dark");
    await waitFor(() => expect(fake.looks).toBe(2));
    schemeListeners.forEach((l) => l());
    expect(fake.looks).toBe(3);
    document.documentElement.removeAttribute("data-theme");
  });

  it("shows the address a hovered link goes to, and F6 leaves", () => {
    const { fake, props } = make();
    fake.onHover("https://example.com/");
    return waitFor(() =>
      expect(screen.getByText("https://example.com/")).toBeInTheDocument(),
    ).then(() => {
      fake.onLeave();
      expect(props.onLeave).toHaveBeenCalled();
      fake.onHover(null);
    });
  });

  it("announces a program's clipboard write with an Undo, and a refused one as an error", async () => {
    const { fake } = make();
    const undo = vi.fn();
    fake.onClipboardWrite({ kind: "copied", chars: 5, undo });
    const copied = toasts.items.at(-1);
    expect(copied?.message).toBe("Terminal copied 5 characters");
    expect(copied?.action?.label).toBe("Undo");
    await toasts.act(copied?.id ?? 0);
    expect(undo).toHaveBeenCalledOnce();
    fake.onClipboardWrite({ kind: "refused", chars: 200_000 });
    const refused = toasts.items.at(-1);
    expect(refused?.tone).toBe("error");
    expect(refused?.message).toContain("200000 characters");
    toasts.dismiss(refused?.id ?? 0);
  });

  it("fits the emulator again when its area changes", () => {
    let report: () => void = () => {};
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(callback: () => void) {
          report = callback;
        }
        observe() {}
        disconnect() {}
      },
    );
    const { fake } = make();
    const fit = vi.spyOn(fake, "fit");
    report();
    expect(fit).toHaveBeenCalledTimes(1);
  });

  it("gives the emulator back when it goes away", () => {
    const { fake, view } = make();
    view.unmount();
    expect(fake.mounted).toBeNull();
    expect(schemeListeners).toEqual([]);
    fake.onHover("x");
    fake.onLeave();
    const before = toasts.items.length;
    fake.onClipboardWrite({ kind: "refused", chars: 1 });
    expect(toasts.items).toHaveLength(before);
  });

  describe("the right-click menu", () => {
    async function open(selection: boolean) {
      const made = make();
      made.fake.selection = selection;
      await fireEvent.contextMenu(
        screen.getByRole("group", { name: "Terminal 2, web" }),
        {
          clientX: 30,
          clientY: 20,
        },
      );
      return made;
    }

    it("keeps the menu inside the box when opened near its far corner", async () => {
      vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(
        100,
      );
      vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(
        80,
      );
      vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
        left: 0,
        top: 0,
        width: 400,
        height: 300,
        right: 400,
        bottom: 300,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      });
      make();
      await fireEvent.contextMenu(
        screen.getByRole("group", { name: "Terminal 2, web" }),
        { clientX: 395, clientY: 295 },
      );
      const menu = await screen.findByRole("menu", {
        name: "Terminal actions",
      });
      await waitFor(() => expect(menu.style.left).toBe("300px"));
      expect(menu.style.top).toBe("220px");
    });

    it("keeps focus on the menu's current item when the pointer goes down on it", async () => {
      await open(true);
      const menu = screen.getByRole("menu", { name: "Terminal actions" });
      const down = new Event("pointerdown", {
        bubbles: true,
        cancelable: true,
      });
      menu.dispatchEvent(down);
      expect(down.defaultPrevented).toBe(true);
    });

    it("offers Copy, Paste, Select all and Clear, and focuses the first that works", async () => {
      await open(true);
      const menu = screen.getByRole("menu", { name: "Terminal actions" });
      expect(menu).toBeInTheDocument();
      await waitFor(() =>
        expect(screen.getByRole("menuitem", { name: "Copy" })).toHaveFocus(),
      );
      expect(
        screen.getByRole("menuitem", { name: "Select all" }),
      ).toBeInTheDocument();
      expect(
        screen.getByRole("menuitem", { name: "Clear" }),
      ).toBeInTheDocument();
    });

    it("pastes the clipboard from the menu, also with nothing selected", async () => {
      const { fake } = await open(false);
      await fireEvent.click(screen.getByRole("menuitem", { name: "Paste" }));
      expect(fake.pastes).toBe(1);
      expect(fake.focused).toBe(1);
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it("copies the selection and gives focus back to the terminal", async () => {
      const { fake } = await open(true);
      await fireEvent.click(screen.getByRole("menuitem", { name: "Copy" }));
      expect(fake.copies).toBe(1);
      expect(fake.focused).toBe(1);
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it("turns Copy off with nothing selected, and selects all or clears on request", async () => {
      const { fake } = await open(false);
      expect(screen.getByRole("menuitem", { name: "Copy" })).toBeDisabled();
      await waitFor(() =>
        expect(screen.getByRole("menuitem", { name: "Paste" })).toHaveFocus(),
      );
      await fireEvent.click(
        screen.getByRole("menuitem", { name: "Select all" }),
      );
      expect(fake.selectedAll).toBe(1);
      await fireEvent.contextMenu(
        screen.getByRole("group", { name: "Terminal 2, web" }),
      );
      await fireEvent.click(screen.getByRole("menuitem", { name: "Clear" }));
      expect(fake.cleared).toBe(1);
    });

    it("moves with the arrows, wraps, and closes on Escape", async () => {
      await open(true);
      const menu = screen.getByRole("menu");
      const copy = screen.getByRole("menuitem", { name: "Copy" });
      await waitFor(() => expect(copy).toHaveFocus());
      await fireEvent.keyDown(menu, { key: "ArrowDown" });
      expect(screen.getByRole("menuitem", { name: "Paste" })).toHaveFocus();
      await fireEvent.keyDown(menu, { key: "ArrowUp" });
      await fireEvent.keyDown(menu, { key: "ArrowUp" });
      expect(screen.getByRole("menuitem", { name: "Clear" })).toHaveFocus();
      await fireEvent.keyDown(menu, { key: "a" });
      expect(menu).toBeInTheDocument();
      await fireEvent.keyDown(menu, { key: "Escape" });
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it("closes when focus leaves it, without taking focus back", async () => {
      const { fake } = await open(true);
      const menu = screen.getByRole("menu");
      await fireEvent.focusOut(menu, { relatedTarget: document.body });
      expect(screen.queryByRole("menu")).toBeNull();
      expect(fake.focused).toBe(0);
    });

    it("stays open while focus moves between its own items", async () => {
      await open(true);
      const menu = screen.getByRole("menu");
      await fireEvent.focusOut(menu, {
        relatedTarget: screen.getByRole("menuitem", { name: "Clear" }),
      });
      expect(screen.getByRole("menu")).toBeInTheDocument();
    });
  });

  describe("find", () => {
    function openFind(fake: FakeScreen) {
      fake.onFind();
      return screen.findByRole("textbox", { name: "Find in terminal" });
    }

    it("opens on Ctrl+Shift+F with the box focused, searches as you type and counts", async () => {
      const { fake } = make();
      expect(screen.queryByRole("search")).toBeNull();
      const box = await openFind(fake);
      await waitFor(() => expect(box).toHaveFocus());
      await fireEvent.input(box, { target: { value: "line 7" } });
      expect(fake.finds).toEqual([
        { query: "line 7", direction: "next", incremental: true },
      ]);
      expect(screen.getByRole("status").textContent).toBe("");
      fake.onFindResults(0, 3);
      await waitFor(() =>
        expect(screen.getByRole("status")).toHaveTextContent("1 of 3"),
      );
      fake.findHit = false;
      await fireEvent.click(screen.getByRole("button", { name: "Next" }));
      await waitFor(() =>
        expect(screen.getByRole("status")).toHaveTextContent("No matches"),
      );
    });

    it("goes to the next and previous match with the buttons and with Enter and Shift+Enter", async () => {
      const { fake } = make();
      const box = await openFind(fake);
      await fireEvent.input(box, { target: { value: "x" } });
      await fireEvent.click(screen.getByRole("button", { name: "Next" }));
      await fireEvent.click(screen.getByRole("button", { name: "Previous" }));
      await fireEvent.keyDown(box, { key: "Enter" });
      await fireEvent.keyDown(box, { key: "Enter", shiftKey: true });
      expect(fake.finds.slice(1).map((f) => f.direction)).toEqual([
        "next",
        "previous",
        "next",
        "previous",
      ]);
    });

    it("clears the highlights when the box is emptied, and does not search for nothing", async () => {
      const { fake } = make();
      const box = await openFind(fake);
      await fireEvent.input(box, { target: { value: "x" } });
      fake.onFindResults(0, 2);
      await fireEvent.input(box, { target: { value: "" } });
      expect(fake.clearedFinds).toBe(1);
      expect(fake.finds).toHaveLength(1);
      await waitFor(() =>
        expect(screen.getByRole("status").textContent).toBe(""),
      );
      await fireEvent.keyDown(box, { key: "Enter" });
      expect(fake.finds).toHaveLength(1);
      await fireEvent.keyDown(box, { key: "a" });
    });

    it("closes on Escape and on Close, clears the highlights and gives focus back", async () => {
      const { fake } = make();
      const box = await openFind(fake);
      await fireEvent.input(box, { target: { value: "x" } });
      await fireEvent.keyDown(box, { key: "Escape" });
      expect(screen.queryByRole("search")).toBeNull();
      expect(fake.clearedFinds).toBe(1);
      expect(fake.focused).toBe(1);
      await openFind(fake);
      await fireEvent.click(screen.getByRole("button", { name: "Close" }));
      expect(screen.queryByRole("search")).toBeNull();
    });
  });

  it("ignores find events after the view is gone", () => {
    const { fake, view } = make();
    view.unmount();
    fake.onFind();
    fake.onFindResults(0, 1);
    expect(screen.queryByRole("search")).toBeNull();
  });

  it("follows the shared text size", async () => {
    const { fake } = make();
    expect(fake.fontSize).toBe(terminalFontSize.size);
    terminalFontSize.step(2);
    await waitFor(() => expect(fake.fontSize).toBe(terminalFontSize.size));
    terminalFontSize.reset();
  });
});
