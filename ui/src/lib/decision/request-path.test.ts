// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import {
  displayPath,
  looksSecret,
  PATH_DISPLAY_CHARS,
  pathParts,
} from "./request-path.ts";

describe("looksSecret", () => {
  it("flags known prefixes and long mixed tokens only", () => {
    expect(looksSecret("ghp_abc")).toBe(true);
    expect(looksSecret("sk-live")).toBe(true);
    expect(looksSecret("xoxb-1")).toBe(true);
    expect(looksSecret("a1b2c3d4e5f6a7b8c9d0e1f2")).toBe(true);
    expect(looksSecret("abcdefghijklmnopqrstuvwxyz")).toBe(false);
    expect(looksSecret("0123456789012345678901234")).toBe(false);
    expect(looksSecret("models")).toBe(false);
  });
});

describe("pathParts and displayPath", () => {
  it("splits at slashes and keeps every character", () => {
    expect(
      pathParts("/a/b")
        .map((p) => p.text)
        .join(""),
    ).toBe("/a/b");
  });
  it("leaves a long run that does not look like a credential as plain text", () => {
    expect(pathParts("/abcdefghijklmnopqrstuvwxyz/x")).toEqual([
      { text: "/abcdefghijklmnopqrstuvwxyz/x", secret: false },
    ]);
  });
  it("starts with a secret and ends on one without empty plain parts", () => {
    expect(pathParts("ghp_abcdefghijklmnopqrstuvwx1")).toEqual([
      { text: "ghp_abcdefghijklmnopqrstuvwx1", secret: true },
    ]);
    expect(pathParts("sk-a1/ghp_abcdefghijklmnopqrstuvwx1/sk-b2")).toEqual([
      { text: "sk-a1", secret: true },
      { text: "/", secret: false },
      { text: "ghp_abcdefghijklmnopqrstuvwx1", secret: true },
      { text: "/", secret: false },
      { text: "sk-b2", secret: true },
    ]);
  });
  it("hides a token inside a segment, as in /bot<token>/send", () => {
    expect(
      displayPath("/bot123/ghp_abcdefghijklmnopqrstuvwx1/send", {
        reveal: false,
        full: false,
      }).text,
    ).toBe("/bot123/\u2026/send");
  });
  it("hides a secret segment until revealed", () => {
    const path = "/bot/a1b2c3d4e5f6a7b8c9d0e1f2/send";
    expect(displayPath(path, { reveal: false, full: false })).toEqual({
      text: "/bot/…/send",
      hidden: true,
      cut: false,
    });
    expect(displayPath(path, { reveal: true, full: false }).text).toBe(path);
  });
  it("cuts a long path unless full", () => {
    const path = `/${"x/".repeat(100)}`;
    const cut = displayPath(path, { reveal: false, full: false });
    expect(cut.cut).toBe(true);
    expect(cut.text.length).toBe(PATH_DISPLAY_CHARS + 1);
    expect(displayPath(path, { reveal: false, full: true }).text).toBe(path);
  });
});
