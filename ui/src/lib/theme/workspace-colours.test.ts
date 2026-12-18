// SPDX-License-Identifier: AGPL-3.0-or-later
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { contrast, PALETTES, type Scheme } from "./palette.ts";
import {
  ACCENT_COLOURS,
  accentLabel,
  accentStyle,
  accentToken,
} from "./workspace-colours.ts";

const css = readFileSync(join(import.meta.dirname, "tokens.css"), "utf8");

/** The shade of a workspace colour in tokens.css for one scheme. */
function shade(name: string, scheme: Scheme): string {
  const rule = new RegExp(
    `${name}:\\s*light-dark\\(\\s*(#[0-9a-f]{6})\\s*,\\s*(#[0-9a-f]{6})\\s*\\)`,
    "i",
  ).exec(css);
  if (!rule) throw new Error(`${name} missing from tokens.css`);
  return (scheme === "light" ? rule[1] : rule[2]) as string;
}

describe("workspace colours", () => {
  it("tokens.css declares exactly the colours the picker offers", () => {
    const declared = [...css.matchAll(/--ws-colour-([a-z]+):/g)].map(
      (m) => m[1],
    );
    expect(declared).toEqual([...ACCENT_COLOURS]);
  });

  for (const [set, schemes] of Object.entries(PALETTES)) {
    for (const scheme of ["light", "dark"] as const) {
      for (const colour of ACCENT_COLOURS) {
        for (const surface of ["bg", "surface", "surface-raised"] as const) {
          it(`${colour} is at least 4.5:1 on ${surface} in ${set}, ${scheme}`, () => {
            expect(
              contrast(
                shade(accentToken(colour), scheme),
                schemes[scheme][surface],
              ),
            ).toBeGreaterThanOrEqual(4.5);
          });
        }
      }
    }
  }

  it("sets --ws-accent from the colour's token, and nothing for none", () => {
    expect(accentStyle("teal")).toBe("--ws-accent: var(--ws-colour-teal)");
    expect(accentStyle(null)).toBeUndefined();
    expect(accentStyle(undefined)).toBeUndefined();
  });

  it("shows a colour's name with a capital", () => {
    expect(accentLabel("purple")).toBe("Purple");
  });
});
