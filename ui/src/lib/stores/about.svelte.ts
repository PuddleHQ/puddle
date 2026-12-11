// SPDX-License-Identifier: AGPL-3.0-or-later
// The build this page talks to: the version and commit the host reports. The server's own build is
// the right one to show, also when a browser is pointed at another machine's Puddle.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";

/** What the footer and the About dialog show when the host cannot be read. */
export const UNKNOWN = "unknown";

export class About {
  /** Puddle's version, or `null` until it is read. */
  version = $state<string | null>(null);
  /** The commit the build was made from (9 characters, or `dev`), or `null` until it is read. */
  commit = $state<string | null>(null);
  /** What to show as the version: `dev` for a build that was not stamped, else the version; `null` until read. */
  get shown(): string | null {
    return this.commit === "dev" ? "dev" : this.version;
  }
  readonly #api: Pick<ApiClient, "GET">;

  constructor(api: Pick<ApiClient, "GET"> = defaultApi) {
    this.#api = api;
  }

  /** Reads the build. A failed read leaves what is on screen: the line is a nicety, never an error. */
  async load(): Promise<void> {
    try {
      const { data } = await this.#api.GET("/api/health");
      if (data) {
        this.version = data.version;
        this.commit = data.commit;
      }
    } catch {
      // The footer shows "unknown".
    }
  }
}

export const about = new About();
