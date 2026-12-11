// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import {
  FONT_SIZE_DEFAULT,
  FONT_SIZE_KEY,
  FONT_SIZE_MAX,
  FONT_SIZE_MIN,
  clampFontSize,
  loadFontSize,
  saveFontSize,
} from "./font-size.ts";

function storage(initial: Record<string, string> = {}) {
  const data = { ...initial };
  return {
    data,
    getItem: (k: string) => data[k] ?? null,
    setItem: (k: string, v: string) => {
      data[k] = v;
    },
  };
}

describe("terminal text size storage", () => {
  it("keeps 10 to 24 px", () => {
    expect(clampFontSize(9)).toBe(FONT_SIZE_MIN);
    expect(clampFontSize(25)).toBe(FONT_SIZE_MAX);
    expect(clampFontSize(16.4)).toBe(16);
    expect(clampFontSize(14)).toBe(14);
  });

  it("reads a stored size, clamped, and falls back to 14 for anything else", () => {
    expect(loadFontSize(storage({ [FONT_SIZE_KEY]: "18" }))).toBe(18);
    expect(loadFontSize(storage({ [FONT_SIZE_KEY]: "99" }))).toBe(24);
    expect(loadFontSize(storage({ [FONT_SIZE_KEY]: "abc" }))).toBe(
      FONT_SIZE_DEFAULT,
    );
    expect(loadFontSize(storage())).toBe(FONT_SIZE_DEFAULT);
    expect(loadFontSize(undefined)).toBe(FONT_SIZE_DEFAULT);
    expect(
      loadFontSize({
        getItem: () => {
          throw new Error("blocked");
        },
        setItem: () => {},
      }),
    ).toBe(FONT_SIZE_DEFAULT);
  });

  it("stores a size, and survives storage that refuses", () => {
    const s = storage();
    saveFontSize(s, 20);
    expect(s.data[FONT_SIZE_KEY]).toBe("20");
    saveFontSize(undefined, 20);
    expect(() =>
      saveFontSize(
        {
          getItem: () => null,
          setItem: () => {
            throw new Error("full");
          },
        },
        20,
      ),
    ).not.toThrow();
  });
});
