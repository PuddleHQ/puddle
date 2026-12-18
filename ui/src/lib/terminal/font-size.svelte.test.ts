// SPDX-License-Identifier: AGPL-3.0-or-later
import { beforeEach, describe, expect, it } from "vitest";
import { FONT_SIZE_KEY } from "./font-size.ts";
import { terminalFontSize } from "./font-size.svelte.ts";

beforeEach(() => {
  localStorage.clear();
  terminalFontSize.reset();
});

describe("the terminal text size", () => {
  it("starts at 14, steps by one pixel and stops at 10 and at 24", () => {
    expect(terminalFontSize.size).toBe(14);
    terminalFontSize.step(1);
    expect(terminalFontSize.size).toBe(15);
    terminalFontSize.step(-1);
    terminalFontSize.step(-1);
    expect(terminalFontSize.size).toBe(13);
    for (let i = 0; i < 30; i++) terminalFontSize.step(-1);
    expect(terminalFontSize.size).toBe(10);
    for (let i = 0; i < 30; i++) terminalFontSize.step(1);
    expect(terminalFontSize.size).toBe(24);
  });

  it("keeps the size for the next page and goes back to 14 on reset", () => {
    terminalFontSize.step(3);
    expect(localStorage.getItem(FONT_SIZE_KEY)).toBe("17");
    terminalFontSize.reset();
    expect(terminalFontSize.size).toBe(14);
    expect(localStorage.getItem(FONT_SIZE_KEY)).toBe("14");
  });
});
