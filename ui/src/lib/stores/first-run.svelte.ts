// SPDX-License-Identifier: AGPL-3.0-or-later
// Whether the first-run flow has been through, as the API keeps it (in Puddle's settings).
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import type { components } from "#lib/api/schema.d.ts";
import { sentence } from "#lib/format/sentence.ts";

export type FirstRun = components["schemas"]["FirstRun"];
export type Status = "loading" | "ready" | "failed";

type StoreApi = Pick<ApiClient, "GET" | "PUT" | "POST">;

export class FirstRunStore {
  state = $state.raw<FirstRun | null>(null);
  status = $state<Status>("loading");
  /** Windows' confirmation is open, or Puddle is waiting for it. */
  trusting = $state(false);
  /** What the last press of "Trust it now" came back with, besides the new state. */
  trustResult = $state.raw<{ waiting: boolean; detail: string | null } | null>(
    null,
  );
  /** Why the last press did not reach Puddle's service, in words. */
  trustError = $state<string | null>(null);

  readonly #api: StoreApi;

  constructor(api: StoreApi = defaultApi) {
    this.#api = api;
  }

  /** Reads the state; never throws. */
  async load(): Promise<void> {
    this.trustResult = null;
    this.trustError = null;
    try {
      const { data } = await this.#api.GET("/api/first-run");
      if (data) {
        this.state = data;
        this.status = "ready";
      } else if (this.state === null) {
        this.status = "failed";
      }
    } catch {
      if (this.state === null) this.status = "failed";
    }
  }

  /**
   * Asks Puddle to trust its development certificate; on Windows the user answers a confirmation
   * meanwhile, which can take up to two minutes. One request at a time; never throws.
   */
  async trust(): Promise<void> {
    if (this.trusting) return;
    this.trusting = true;
    this.trustResult = null;
    this.trustError = null;
    try {
      const { data, error } = await this.#api.POST(
        "/api/dev-certificate/trust",
      );
      if (data) {
        const base = this.state;
        if (base)
          this.state = { ...base, dev_certificate: data.dev_certificate };
        this.trustResult = { waiting: data.waiting, detail: data.detail };
      } else {
        this.trustError = error?.message
          ? sentence(error.message)
          : "Puddle refused that.";
      }
    } catch {
      this.trustError = "Puddle's service isn't answering.";
    } finally {
      this.trusting = false;
    }
  }

  /**
   * Tells Puddle which step the person is on, so reopening the flow resumes there. Best effort: a
   * failure only means the flow restarts at the first step, so it never throws or shows anything.
   */
  async recordStep(step: NonNullable<FirstRun["step"]>): Promise<void> {
    try {
      await this.#api.PUT("/api/first-run", { body: { step } });
    } catch {
      // Resuming is a convenience; the flow works without it.
    }
  }

  /** Records that the flow was finished or skipped; says why when Puddle could not keep that. */
  async complete(): Promise<{ ok: true } | { ok: false; message: string }> {
    try {
      const { data, error } = await this.#api.PUT("/api/first-run", {
        body: { completed: true },
      });
      if (!data) {
        return {
          ok: false,
          message:
            error?.error === "newer_settings"
              ? "These settings were saved by a newer Puddle. Update Puddle to change them."
              : (error?.message ?? "Puddle refused that."),
        };
      }
      this.state = data;
      this.status = "ready";
      return { ok: true };
    } catch {
      return { ok: false, message: "Puddle's service isn't answering." };
    }
  }
}

export const firstRun = new FirstRunStore();
