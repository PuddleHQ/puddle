// SPDX-License-Identifier: AGPL-3.0-or-later
// The user's global settings and consents, as the API holds them (nothing is kept in the page:
// the API port changes on every launch). Every change replaces the whole settings document, so
// saves run one after another, each built from the answer to the one before.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import { sentence } from "#lib/format/sentence.ts";
import type { components } from "#lib/api/schema.d.ts";
import {
  bodyFrom,
  MS_TERMS_VERSION,
  unreadableReason,
  type GlobalBody,
  type GlobalView,
} from "#lib/settings/model.ts";
import { readFailure, SERVICE_DOWN } from "./read-failure.ts";

type Consents = components["schemas"]["Consents"];
type StoreApi = Pick<ApiClient, "GET" | "PUT">;

export type Status = "loading" | "ready" | "failed" | "newer";
export type SaveResult = { ok: true } | { ok: false; message: string };
type Patch = Parameters<typeof bodyFrom>[1];

export class GlobalSettings {
  status = $state<Status>("loading");
  view = $state.raw<GlobalView | null>(null);
  consents = $state.raw<Consents | null>(null);
  /** Why the settings can't be read, when the API says (a damaged settings file). */
  reason = $state<string | null>(null);
  readonly #api: StoreApi;
  #queue: Promise<unknown> = Promise.resolve();
  /** Counts the saves that landed, so a read that began before one can tell its answer is older. */
  #saved = 0;

  constructor(api: StoreApi = defaultApi) {
    this.#api = api;
  }

  /** Reads settings and consents; true when what is on screen is now current. `quiet` keeps what is on screen if it fails (with nothing on screen it records the failure). */
  async load(quiet = false): Promise<boolean> {
    if (!quiet) {
      this.status = "loading";
      this.reason = null;
    }
    const saved = this.#saved;
    try {
      const [settings, consents] = await Promise.all([
        this.#api.GET("/api/settings"),
        this.#api.GET("/api/consents"),
      ]);
      if (this.#saved !== saved && this.view) {
        // A save landed while this read was out: its answer is older than what is on screen.
        if (this.status === "loading") this.status = "ready";
        return true;
      }
      if (settings.data && consents.data) {
        this.view = settings.data;
        this.consents = consents.data;
        this.status = "ready";
        return true;
      } else if (!quiet || !this.view) {
        this.status =
          settings.error?.error === "newer_settings" ? "newer" : "failed";
        this.reason =
          unreadableReason(settings.error, consents.error) ??
          (settings.data
            ? readFailure(consents.error, consents.response)
            : readFailure(settings.error, settings.response));
      }
    } catch {
      if (!quiet || !this.view) {
        this.status = "failed";
        this.reason = SERVICE_DOWN;
      }
    }
    return false;
  }

  /** Saves a change to the settings document. */
  save(patch: Patch): Promise<SaveResult> {
    return this.#serial(() => this.#put(patch));
  }

  /**
   * Records the user's agreement to Microsoft's terms, then chooses its server and sets the
   * telemetry choice from the popup. Declining records nothing: the popup just closes.
   */
  grantMicrosoft(telemetry: boolean): Promise<SaveResult> {
    return this.#serial(async () => {
      try {
        const { data, error } = await this.#api.PUT("/api/consents/{kind}", {
          params: { path: { kind: "vscode_server" } },
          body: { decision: "granted", terms_version: MS_TERMS_VERSION },
        });
        if (!data) return refused(error?.message);
        this.consents = data;
      } catch {
        return unreachable();
      }
      return this.#put({ server: { server: "microsoft", telemetry } });
    });
  }

  /**
   * Withdraws the agreement to Microsoft's terms: records a decline for the terms shown. The API
   * also takes the server choice back to code-server in the same save, so the settings are read
   * again; the server's telemetry and update choices stay. Takes effect when a workspace next starts.
   */
  withdrawMicrosoft(): Promise<SaveResult> {
    return this.#serial(async () => {
      try {
        const { data, error } = await this.#api.PUT("/api/consents/{kind}", {
          params: { path: { kind: "vscode_server" } },
          body: { decision: "declined", terms_version: MS_TERMS_VERSION },
        });
        if (!data) return refused(error?.message);
        this.consents = data;
      } catch {
        return unreachable();
      }
      if (!(await this.load(true))) {
        return {
          ok: false,
          message:
            "Puddle recorded your decision, but could not read the settings again, so the page may still show Microsoft's server. Reload the page.",
        };
      }
      return { ok: true };
    });
  }

  #serial<T>(run: () => Promise<T>): Promise<T> {
    const next = this.#queue.then(run, run);
    this.#queue = next.catch(() => undefined);
    return next;
  }

  async #put(patch: Patch): Promise<SaveResult> {
    if (!this.view) return { ok: false, message: "Settings aren't loaded." };
    const body: GlobalBody = bodyFrom(this.view, patch);
    try {
      const { data, error } = await this.#api.PUT("/api/settings", { body });
      if (!data) {
        if (error?.error === "settings_changed") {
          // Someone else saved since this page read the settings: show theirs, keep the user's
          // edits on screen. Saving again applies only those edits on top.
          await this.load(true);
          return {
            ok: false,
            message:
              "The settings were changed somewhere else (another window or the command line), so nothing was saved. The page now shows the current values; save again to apply your change on top.",
          };
        }
        return error?.error === "newer_settings"
          ? {
              ok: false,
              message:
                "These settings were saved by a newer Puddle. Update Puddle to change them.",
            }
          : refused(error?.message);
      }
      this.view = data;
      this.#saved++;
      return { ok: true };
    } catch {
      return unreachable();
    }
  }
}

const refused = (message?: string): SaveResult => ({
  ok: false,
  message: sentence(message ?? "Puddle couldn't save that."),
});
const unreachable = (): SaveResult => ({
  ok: false,
  message: "Puddle's service isn't answering.",
});

export const globalSettings = new GlobalSettings();
