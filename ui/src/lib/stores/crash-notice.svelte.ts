// SPDX-License-Identifier: AGPL-3.0-or-later
// The notice after Puddle crashed or did not start: asked once per window. The service names the
// newest crash or failed start that was not dismissed; dismissing tells it, so the same one is
// never announced twice (a window that cannot reach the service, or a user who may not read the
// logs, shows nothing).
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import type { components } from "#lib/api/schema.d.ts";

export type CrashNotice = components["schemas"]["CrashNotice"];

/** The sentence the banner says. */
export function crashNoticeText(notice: CrashNotice, date: string): string {
  if (notice.kind === "crash") return `Puddle closed unexpectedly on ${date}.`;
  return notice.detail
    ? `Puddle could not start on ${date}: ${notice.detail}`
    : `Puddle could not start on ${date}.`;
}

export class CrashNoticeStore {
  /** What to announce, or `null` when there is nothing (or it was dismissed). */
  notice = $state<CrashNotice | null>(null);
  #done = false;
  readonly #api: Pick<ApiClient, "GET" | "POST">;

  constructor(api: Pick<ApiClient, "GET" | "POST"> = defaultApi) {
    this.#api = api;
  }

  /** Once per window: asks the service for the notice. Never throws. */
  async check(): Promise<void> {
    if (this.#done) return;
    this.#done = true;
    try {
      const { data } = await this.#api.GET("/api/crash-notice");
      this.notice = data?.notice ?? null;
    } catch {
      this.notice = null;
    }
  }

  /** Hides the notice and records it, so no later launch announces it again. Never throws. */
  async dismiss(): Promise<void> {
    const shown = this.notice;
    this.notice = null;
    if (!shown) return;
    try {
      await this.#api.POST("/api/crash-notice/dismiss", {
        body: { at_ms: shown.at_ms },
      });
    } catch {
      // Not recorded: the next launch asks again, which is a second notice, not a lost one.
    }
  }
}

export const crashNotice = new CrashNoticeStore();
