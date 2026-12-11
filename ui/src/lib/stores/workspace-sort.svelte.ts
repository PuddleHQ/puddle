// SPDX-License-Identifier: AGPL-3.0-or-later
// The order of the workspace list, kept in Puddle's settings (`ui.workspace_sort`) so another
// browser or the desktop app shows the same one. An order an older build kept in this browser's
// storage is carried over once, when the setting is still empty.
import {
  globalSettings as defaultSettings,
  type GlobalSettings,
} from "./global-settings.svelte.ts";
import { browserStorage } from "#lib/theme/theme.ts";
import {
  forgetLegacySort,
  legacySort,
  type SortOrder,
  type SortStorage,
} from "#lib/workspaces/list-view.ts";

export class WorkspaceSort {
  order = $state<SortOrder>("name");
  readonly #settings: Pick<GlobalSettings, "load" | "save" | "view">;
  readonly #storage: () => SortStorage | undefined;

  constructor(
    settings: Pick<GlobalSettings, "load" | "save" | "view"> = defaultSettings,
    storage: () => SortStorage | undefined = browserStorage,
  ) {
    this.#settings = settings;
    this.#storage = storage;
  }

  /** Reads the setting (and carries the browser's old choice over). Never throws. */
  async init(): Promise<void> {
    const old = legacySort(this.#storage());
    if (!this.#settings.view) await this.#settings.load(true);
    const view = this.#settings.view;
    if (!view) {
      // Settings unreadable: show the old choice, leave it where it is.
      if (old) this.order = old;
      return;
    }
    const stored = view.ui.workspace_sort;
    if (stored) {
      this.order = stored;
      if (old) forgetLegacySort(this.#storage());
    } else if (old) {
      this.order = old;
      const saved = await this.#settings.save({ ui: { workspace_sort: old } });
      if (saved.ok) forgetLegacySort(this.#storage());
    }
  }

  /** Applies the order now and saves it; a failed save leaves it applying for this page. */
  async choose(order: SortOrder): Promise<void> {
    this.order = order;
    await this.#settings.save({ ui: { workspace_sort: order } });
  }
}

export const workspaceSort = new WorkspaceSort();
