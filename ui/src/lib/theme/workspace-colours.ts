// SPDX-License-Identifier: AGPL-3.0-or-later
// The colour a workspace can be marked with. The API stores a name; tokens.css holds the shades.
import type { components } from "#lib/api/schema.d.ts";

export type AccentColour = components["schemas"]["AccentColour"];

export const ACCENT_COLOURS: readonly AccentColour[] = [
  "red",
  "orange",
  "yellow",
  "green",
  "teal",
  "blue",
  "purple",
  "pink",
];

/** The custom property that holds a colour's shade. */
export function accentToken(colour: AccentColour): string {
  return `--ws-colour-${colour}`;
}

/** The inline style that sets `--ws-accent` for a marked element; undefined when there is none. */
export function accentStyle(
  colour: AccentColour | null | undefined,
): string | undefined {
  return colour ? `--ws-accent: var(${accentToken(colour)})` : undefined;
}

/** The name as shown ("Teal"). */
export function accentLabel(colour: AccentColour): string {
  return colour.charAt(0).toUpperCase() + colour.slice(1);
}
