// SPDX-License-Identifier: AGPL-3.0-or-later
import { sentence } from "#lib/format/sentence.ts";
import {
  globalSettings,
  type SaveResult,
} from "#lib/stores/global-settings.svelte.ts";
import {
  applyDensity,
  isDensityChoice,
  loadDensity,
  saveDensity,
  type DensityChoice,
} from "./density.ts";
import { browserStorage } from "./theme.ts";

/**
 * The reactive density choice, kept the way the theme is: the stored choice lives in Puddle's
 * settings, and an inline script in app.html puts the localStorage hint on <html> before anything
 * is styled. `init()` once in the root layout, then `sync()`.
 */
class DensityState {
  choice = $state<DensityChoice>("comfortable");
  /** Counts the choices made, so `sync()` can tell one came in while it read. */
  #chosen = 0;

  init(): void {
    this.choice = loadDensity(browserStorage());
    applyDensity(document.documentElement, this.choice);
  }

  /** Applies the choice stored in the settings, once they are read. */
  async sync(): Promise<void> {
    const chosen = this.#chosen;
    await globalSettings.load(true);
    const view = globalSettings.view;
    if (!view) return; // not readable: the hint stays
    if (this.#chosen !== chosen) return; // chosen meanwhile: newer than what was read
    const stored = view.ui.density ?? "comfortable";
    if (isDensityChoice(stored)) this.remember(stored);
  }

  /** Applies a choice at once and stores it in the settings; on failure it still applies this time and the result says why it was not saved. */
  async set(choice: DensityChoice): Promise<SaveResult> {
    this.preview(choice);
    if (!globalSettings.view) await globalSettings.load(true);
    if (!globalSettings.view) {
      return {
        ok: false,
        message: globalSettings.reason ?? "Settings aren't loaded.",
      };
    }
    const result = await globalSettings.save({ ui: { density: choice } });
    if (!result.ok) return { ok: false, message: sentence(result.message) };
    this.remember(choice);
    return result;
  }

  /** Applies a choice without storing it, hint included: the Settings screen shows it until Save or Discard. */
  preview(choice: DensityChoice): void {
    this.#chosen++;
    this.#apply(choice);
  }

  /** Applies a choice that the settings hold (read or saved) and keeps the hint for the next load. */
  remember(choice: DensityChoice): void {
    this.#apply(choice);
    saveDensity(browserStorage(), choice);
  }

  #apply(choice: DensityChoice): void {
    this.choice = choice;
    applyDensity(document.documentElement, choice);
  }
}

export const density = new DensityState();
