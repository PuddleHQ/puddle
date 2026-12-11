// SPDX-License-Identifier: AGPL-3.0-or-later
// The download of the workspace image a person starts ahead of the first create. It never starts
// by itself: only `start` (a click) asks the host to fetch anything.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import type { components } from "#lib/api/schema.d.ts";
import { live, type LiveSource } from "./live.svelte.ts";
import { readFailure } from "./read-failure.ts";

export type ImageDownloadState = components["schemas"]["ImageDownload"];
type StoreApi = Pick<ApiClient, "GET" | "POST" | "DELETE">;

const IDLE: ImageDownloadState = {
  state: "idle",
  bytes_done: null,
  bytes_total: null,
  reason: null,
};

const isDownload = (value: unknown): value is ImageDownloadState =>
  typeof value === "object" &&
  value !== null &&
  typeof (value as { state?: unknown }).state === "string";

export class ImageDownload {
  /** Where the host says the download stands; idle until the first answer. */
  download = $state.raw<ImageDownloadState>(IDLE);
  /** Why the last start or cancel was refused or did not reach the host; `null` otherwise. */
  problem = $state<string | null>(null);
  /** Events heard so far: an answer that was asked before one is older than it and is dropped. */
  #heard = 0;
  readonly #api: StoreApi;
  readonly #source: LiveSource | undefined;

  constructor(
    api: StoreApi = defaultApi,
    source: LiveSource | undefined = live,
  ) {
    this.#api = api;
    this.#source = source;
  }

  /** Whether bytes are moving (downloading, or unpacking what came). */
  get running(): boolean {
    return (
      this.download.state === "downloading" ||
      this.download.state === "unpacking"
    );
  }

  /** The share done, 0 to 100, or `null` while the total is not known. */
  get share(): number | null {
    const { bytes_done: done, bytes_total: total } = this.download;
    if (done === null || total === null || total <= 0) return null;
    return Math.min(100, Math.floor((done / total) * 100));
  }

  /** Reads where it stands. A failed read keeps what is shown: the step is a courtesy. */
  async load(): Promise<void> {
    const asked = this.#heard;
    try {
      const { data } = await this.#api.GET("/api/image-download");
      if (data && asked === this.#heard) this.download = data;
    } catch {
      // Stays as it was.
    }
  }

  /** Reads now and follows the host's reports; returns the function that stops listening. */
  start(): () => void {
    void this.load();
    const unsubscribe = this.#source?.subscribe({
      event: (event) => {
        const e = event as { type?: unknown; download?: unknown } | null;
        if (e?.type === "image_download_changed" && isDownload(e.download)) {
          this.#heard++;
          this.download = e.download;
        }
      },
      resync: () => void this.load(),
    });
    return () => unsubscribe?.();
  }

  /** The click: asks the host to download the image now. */
  async begin(): Promise<void> {
    await this.#answer(() => this.#api.POST("/api/image-download"));
  }

  /** Stops it; what was fetched stays, so the next start continues from it. */
  async cancel(): Promise<void> {
    await this.#answer(() => this.#api.DELETE("/api/image-download"));
  }

  async #answer(
    call: () => Promise<{
      data?: ImageDownloadState;
      error?: { message?: string };
      response: Response;
    }>,
  ): Promise<void> {
    this.problem = null;
    const asked = this.#heard;
    try {
      const { data, error, response } = await call();
      // A quick download can finish, and say so on the stream, before this answer arrives.
      if (data) {
        if (asked === this.#heard) this.download = data;
      } else this.problem = readFailure(error, response);
    } catch {
      this.problem = "Puddle did not answer. Try again in a moment.";
    }
  }
}

export const imageDownload = new ImageDownload();
