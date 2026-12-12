// SPDX-License-Identifier: AGPL-3.0-or-later
// The palettes as people choose them: a name each.
import { PALETTE_CHOICES, type PaletteChoice } from "./palette.ts";

export interface PaletteOption {
  value: PaletteChoice;
  label: string;
}

export const PALETTE_INFO: Record<PaletteChoice, { label: string }> = {
  pond: { label: "Pond" },
  dusk: { label: "Dusk" },
  meadow: { label: "Meadow" },
  ember: { label: "Ember" },
  graphite: { label: "Graphite" },
  custom: { label: "Custom" },
};

export const PALETTE_OPTIONS: readonly PaletteOption[] = PALETTE_CHOICES.map(
  (value) => ({ value, ...PALETTE_INFO[value] }),
);
