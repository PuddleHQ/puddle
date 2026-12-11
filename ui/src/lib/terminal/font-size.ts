// SPDX-License-Identifier: AGPL-3.0-or-later
// The terminal's text size, in pixels: one choice per user (this browser or app profile), kept in
// local storage and shared by every terminal sub-tab. Storage can be unavailable, so every access
// is guarded and the size still applies for this page.
import type { StorageLike } from "#lib/theme/theme.ts";

export const FONT_SIZE_KEY = "puddle.terminal-font-size";
export const FONT_SIZE_MIN = 10;
export const FONT_SIZE_MAX = 24;
export const FONT_SIZE_DEFAULT = 14;

export function clampFontSize(value: number): number {
  return Math.min(FONT_SIZE_MAX, Math.max(FONT_SIZE_MIN, Math.round(value)));
}

export function loadFontSize(storage: StorageLike | undefined): number {
  try {
    const stored = Number(storage?.getItem(FONT_SIZE_KEY));
    return Number.isFinite(stored) && stored !== 0
      ? clampFontSize(stored)
      : FONT_SIZE_DEFAULT;
  } catch {
    return FONT_SIZE_DEFAULT;
  }
}

export function saveFontSize(
  storage: StorageLike | undefined,
  size: number,
): void {
  try {
    storage?.setItem(FONT_SIZE_KEY, String(size));
  } catch {
    // Not persisted; the size still applies for this page.
  }
}
