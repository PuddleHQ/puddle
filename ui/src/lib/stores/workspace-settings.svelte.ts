// SPDX-License-Identifier: AGPL-3.0-or-later
// One workspace's settings: its overrides, what is in effect, and the global values the
// "use the global setting" choices name. A change is saved at once and replaces the overrides
// (the API replaces, so every save sends the whole layer).
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import { sentence } from "#lib/format/sentence.ts";
import type { components } from "#lib/api/schema.d.ts";
import { unreadableReason } from "#lib/settings/model.ts";
import { readFailure, SERVICE_DOWN } from "./read-failure.ts";
import type { Layer } from "#lib/workspaces/settings.ts";

type Effective = components["schemas"]["EffectiveSettings"];
export type Tools = components["schemas"]["WorkspaceTools"];
export type PortSwitches = components["schemas"]["WorkspacePortSwitches"];
type StoreApi = Pick<ApiClient, "GET" | "PUT">;

export type Status = "loading" | "ready" | "failed";
export type SaveResult = { ok: true } | { ok: false; message: string };

const CHANGED_ELSEWHERE =
  "This workspace's settings were changed somewhere else (another window or the command line), so nothing was saved. The page now shows the current values; make your change again to apply it on top.";

export class WorkspaceSettings {
  status = $state<Status>("loading");
  overrides = $state.raw<Layer | null>(null);
  effective = $state.raw<Effective | null>(null);
  /** This workspace's own tool switches; `null` is Puddle's default (on). */
  tools = $state.raw<Tools>({ mise: null, repo_code: null });
  /** This workspace's own port switches; `null` is Puddle's default (forward new ports on its own). */
  ports = $state.raw<PortSwitches>({ auto_forward: null });
  /** The global mise switch: while it is off the workspace's switches are hidden and do nothing. */
  globalMise = $state(true);
  /** The most CPUs a workspace may have on this computer (the global maximum); 1 until loaded. */
  maxCpus = $state(1);
  /** Fields in the stored document that this Puddle doesn't know. */
  unknownFields = $state.raw<string[]>([]);
  /** What a workspace with no overrides gets: the global values. */
  global = $state.raw<Effective | null>(null);
  /** Why the settings can't be read, when the API says (a damaged settings file). */
  reason = $state<string | null>(null);
  #id = "";
  /** The `revision` of the settings as last read or saved; a save sends it back so a change made elsewhere is refused. */
  #revision: string | null = null;
  /** Calls to `load` and `change` in order, so a slow answer never overwrites a newer one. */
  #ticket = 0;
  /** The save in progress (or done); the next one starts when it settles. */
  #saving: Promise<void> = Promise.resolve();
  readonly #api: StoreApi;

  constructor(api: StoreApi = defaultApi) {
    this.#api = api;
  }

  /** Reads both layers. `quiet` keeps the form on screen while it does (after a failed save). */
  async load(id: string, quiet = false): Promise<void> {
    this.#id = id;
    if (!quiet) {
      this.status = "loading";
      this.reason = null;
    }
    const ticket = ++this.#ticket;
    try {
      const [mine, global] = await Promise.all([
        this.#api.GET("/api/settings/workspaces/{workspace}", {
          params: { path: { workspace: id } },
        }),
        this.#api.GET("/api/settings"),
      ]);
      if (ticket !== this.#ticket) return;
      if (mine.data && global.data) {
        this.#revision = mine.data.revision;
        this.overrides = mine.data.overrides;
        this.tools = mine.data.tools;
        this.ports = mine.data.ports;
        this.globalMise =
          global.data.mise_available && (global.data.tools.mise ?? true);
        this.maxCpus = global.data.effective_limits.max_cpus;
        this.effective = mine.data.effective;
        this.unknownFields = mine.data.unknown_fields;
        this.global = global.data.effective;
        this.status = "ready";
      } else if (!quiet) {
        this.status = "failed";
        this.reason =
          unreadableReason(mine.error, global.error) ??
          (mine.data
            ? readFailure(global.error, global.response)
            : readFailure(mine.error, mine.response));
      }
    } catch {
      if (ticket === this.#ticket && !quiet) {
        this.status = "failed";
        this.reason = SERVICE_DOWN;
      }
    }
  }

  /**
   * Saves one override (or several); `null` makes a setting inherit again. A function builds the
   * patch from the overrides as they stand when the save runs, for a patch that replaces a whole
   * group (the API replaces it) and must not start from a stale copy.
   */
  change(
    patch: Partial<Layer> | ((overrides: Layer) => Partial<Layer>),
  ): Promise<SaveResult> {
    return this.#put(
      (overrides) => ({
        ...overrides,
        ...(typeof patch === "function" ? patch(overrides) : patch),
      }),
      {},
      {},
    );
  }

  /** Saves the tool switches; `null` is Puddle's default again. */
  changeTools(patch: Partial<Tools>): Promise<SaveResult> {
    return this.#put((overrides) => overrides, patch, {});
  }

  /** Saves the port switches; `null` is Puddle's default again. */
  changePorts(patch: Partial<PortSwitches>): Promise<SaveResult> {
    return this.#put((overrides) => overrides, {}, patch);
  }

  /** The API replaces the whole document, so each save sends both parts as stored with the change laid over. */
  #put(
    layer: (overrides: Layer) => Layer,
    tools: Partial<Tools>,
    ports: Partial<PortSwitches>,
  ): Promise<SaveResult> {
    // One save at a time: each body is built from the answer to the one before, so a quick
    // second change cannot overwrite the first.
    const run = this.#saving.then(() => this.#send(layer, tools, ports));
    // `#send` answers every failure as a result, so the chain never breaks.
    this.#saving = run.then(() => undefined);
    return run;
  }

  async #send(
    layer: (overrides: Layer) => Layer,
    tools: Partial<Tools>,
    ports: Partial<PortSwitches>,
  ): Promise<SaveResult> {
    if (!this.overrides)
      return { ok: false, message: "Settings aren't loaded." };
    const ticket = ++this.#ticket;
    try {
      const { data, error } = await this.#api.PUT(
        "/api/settings/workspaces/{workspace}",
        {
          params: { path: { workspace: this.#id } },
          body: {
            overrides: layer(this.overrides),
            tools: { ...this.tools, ...tools },
            ports: { ...this.ports, ...ports },
            revision: this.#revision,
          },
        },
      );
      if (!data) {
        if (error?.error === "settings_changed") {
          // Someone else saved since this page read the settings: show theirs, keep the form on
          // screen. Saving again applies only the user's change on top.
          await this.load(this.#id, true);
          return { ok: false, message: CHANGED_ELSEWHERE };
        }
        return {
          ok: false,
          message: sentence(error?.message ?? "Puddle couldn't save that."),
        };
      }
      if (ticket === this.#ticket) {
        this.#revision = data.revision;
        this.overrides = data.overrides;
        this.tools = data.tools;
        this.ports = data.ports;
        this.effective = data.effective;
      }
      return { ok: true };
    } catch {
      return { ok: false, message: "Puddle's service isn't answering." };
    }
  }
}
