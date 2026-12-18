// SPDX-License-Identifier: AGPL-3.0-or-later
import { browserStorage } from "#lib/theme/theme.ts";
import {
  FONT_SIZE_DEFAULT,
  clampFontSize,
  loadFontSize,
  saveFontSize,
} from "./font-size.ts";

/** The reactive terminal text size every terminal view follows. */
class TerminalFontSize {
  size = $state(loadFontSize(browserStorage()));

  /** Larger by `delta` pixels (negative: smaller), within 10 to 24. */
  step(delta: number): void {
    this.set(this.size + delta);
  }

  reset(): void {
    this.set(FONT_SIZE_DEFAULT);
  }

  set(size: number): void {
    this.size = clampFontSize(size);
    saveFontSize(browserStorage(), this.size);
  }
}

export const terminalFontSize = new TerminalFontSize();
