// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { keyAction, type KeyLike } from "./keys.ts";

const key = (key: string, mods: Partial<KeyLike> = {}): KeyLike => ({
  key,
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  metaKey: false,
  ...mods,
});

describe("keyAction", () => {
  it("keeps the terminal's own shortcuts", () => {
    expect(keyAction(key("C", { ctrlKey: true, shiftKey: true }))).toBe("copy");
    expect(keyAction(key("V", { ctrlKey: true, shiftKey: true }))).toBe(
      "paste",
    );
    expect(keyAction(key("Insert", { shiftKey: true }))).toBe("paste");
    expect(keyAction(key("F6"))).toBe("leave");
  });

  it("takes Ctrl+Shift+F for find, and leaves plain Ctrl+F to the shell", () => {
    expect(keyAction(key("F", { ctrlKey: true, shiftKey: true }))).toBe("find");
    expect(keyAction(key("f", { ctrlKey: true }))).toBe("shell-cancel");
    expect(
      keyAction(key("f", { ctrlKey: true, shiftKey: true, altKey: true })),
    ).toBe("shell-cancel");
  });

  it("takes Ctrl+=, Ctrl++, Ctrl+- and Ctrl+0 for the text size", () => {
    expect(keyAction(key("=", { ctrlKey: true }))).toBe("size-up");
    expect(keyAction(key("+", { ctrlKey: true, shiftKey: true }))).toBe(
      "size-up",
    );
    expect(keyAction(key("-", { ctrlKey: true }))).toBe("size-down");
    expect(keyAction(key("0", { ctrlKey: true }))).toBe("size-reset");
    expect(keyAction(key("-", { ctrlKey: true, shiftKey: true }))).toBe(
      "shell-cancel",
    );
    expect(keyAction(key("0", { ctrlKey: true, shiftKey: true }))).toBe(
      "shell-cancel",
    );
    expect(keyAction(key("-", { ctrlKey: true, altKey: true }))).toBe(
      "shell-cancel",
    );
    expect(keyAction(key("=", { ctrlKey: true, metaKey: true }))).toBe(
      "shell-cancel",
    );
    expect(keyAction(key("-"))).toBe("shell");
    expect(keyAction(key("0"))).toBe("shell");
  });

  it("copies on Ctrl+C only while text is selected, and pastes on Ctrl+V", () => {
    expect(keyAction(key("c", { ctrlKey: true }), true)).toBe("copy-clear");
    expect(keyAction(key("c", { ctrlKey: true }), false)).toBe("shell-cancel");
    expect(keyAction(key("c", { ctrlKey: true }))).toBe("shell-cancel");
    expect(keyAction(key("c", { ctrlKey: true, altKey: true }), true)).toBe(
      "shell-cancel",
    );
    expect(keyAction(key("v", { ctrlKey: true }))).toBe("paste");
    expect(keyAction(key("v", { ctrlKey: true, altKey: true }))).toBe(
      "shell-cancel",
    );
  });

  it("hands Ctrl+R, Ctrl+W, Ctrl+P, F5, F7 and Tab to the shell", () => {
    for (const k of ["r", "w", "p"]) {
      expect(keyAction(key(k, { ctrlKey: true }))).toBe("shell-cancel");
    }
    expect(keyAction(key("F5"))).toBe("shell-cancel");
    expect(keyAction(key("F7"))).toBe("shell-cancel");
    expect(keyAction(key("Tab"))).toBe("shell");
    expect(keyAction(key("a"))).toBe("shell");
    expect(keyAction(key("Insert"))).toBe("shell");
  });

  it("does not cancel a character typed with AltGr", () => {
    expect(
      keyAction(key("@", { ctrlKey: true, altKey: true, altGraph: true })),
    ).toBe("shell");
  });

  it("cancels Alt and Meta combinations and Ctrl+Shift others, and F6 with a modifier goes to the shell", () => {
    expect(keyAction(key("b", { altKey: true }))).toBe("shell-cancel");
    expect(keyAction(key("t", { metaKey: true }))).toBe("shell-cancel");
    expect(keyAction(key("i", { ctrlKey: true, shiftKey: true }))).toBe(
      "shell-cancel",
    );
    expect(keyAction(key("F6", { shiftKey: true }))).toBe("shell-cancel");
  });
});
