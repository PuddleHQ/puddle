// SPDX-License-Identifier: AGPL-3.0-or-later
// Tells the person once that Puddle was updated. The version last seen is kept in Puddle's
// settings (`ui.last_seen_version`): the page's own address changes on every launch, so the
// browser can't keep it. The new version is recorded when the banner is first shown, so a second
// launch shows nothing even if the banner was never dismissed.
import { about as defaultAbout, type About } from "./about.svelte.ts";
import {
  globalSettings as defaultSettings,
  type GlobalSettings,
} from "./global-settings.svelte.ts";
import { decide } from "#lib/whats-new.ts";

export class WhatsNew {
  /** The version to announce, or `null` when there is nothing to say (or it was dismissed). */
  announced = $state<string | null>(null);
  #done = false;
  readonly #about: Pick<About, "load" | "version" | "shown">;
  readonly #settings: Pick<GlobalSettings, "load" | "save" | "view">;

  constructor(
    about: Pick<About, "load" | "version" | "shown"> = defaultAbout,
    settings: Pick<GlobalSettings, "load" | "save" | "view"> = defaultSettings,
  ) {
    this.#about = about;
    this.#settings = settings;
  }

  /** Once per window: compares the running version with the last one seen. Never throws. */
  async check(): Promise<void> {
    if (this.#done) return;
    this.#done = true;
    await this.#about.load();
    // A build that was not stamped (`dev`) has no release to point to.
    const version = this.#about.shown === "dev" ? null : this.#about.version;
    if (version === null) return;
    if (!this.#settings.view) await this.#settings.load(true);
    const view = this.#settings.view;
    if (!view) return;
    const what = decide(view.ui.last_seen_version, version);
    if (what === "none") return;
    if (what === "announce") this.announced = version;
    await this.#settings.save({ ui: { last_seen_version: version } });
  }

  dismiss(): void {
    this.announced = null;
  }
}

export const whatsNew = new WhatsNew();
