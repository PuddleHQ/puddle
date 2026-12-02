// SPDX-License-Identifier: AGPL-3.0-or-later
// The edits on the Settings screen that are not saved yet. The screen shows a stored value with
// the draft laid over it, and Save sends the draft as one change to the settings document.
import type { LocalCategory } from "#lib/decision/local-labels.ts";
import {
  type GlobalTools,
  type Limits,
  type Layer,
  type Ui,
  type VsCodeServer,
} from "./model.ts";

export type LayerKey = Exclude<keyof Layer, "local_toggles">;

export interface Draft {
  /** The editor group names only the fields that changed; `bodyFrom` merges them into the stored group. */
  layer: Partial<Omit<Layer, "local_toggles" | "editor">> & {
    editor?: Partial<NonNullable<Layer["editor"]>>;
  };
  toggles: Partial<Record<LocalCategory, boolean>>;
  server: Partial<VsCodeServer>;
  ui: Partial<Ui>;
  tools: Partial<GlobalTools>;
  limits: Partial<Limits>;
}

export const EMPTY_DRAFT: Draft = {
  layer: {},
  toggles: {},
  server: {},
  ui: {},
  tools: {},
  limits: {},
};

/** Settings that act only when a workspace next starts, with the name the notes use. */
export const NEEDS_RESTART: Partial<Record<LayerKey, string>> = {
  memory: "Default memory",
  cpus: "Default CPUs",
  capture_logins: "Login capture",
};

export const RESTART_NOTE = "Applies when a workspace next starts.";

/**
 * The parts of the settings document a save replaces, built from the draft. The changed
 * categories travel as they are: `bodyFrom` adds them to the stored ones when the save is sent,
 * since saves queue and the stored ones may have changed while this one waited.
 */
export function savePatch(draft: Draft) {
  return {
    layer: draft.layer,
    toggles: draft.toggles,
    server: draft.server,
    ui: draft.ui,
    tools: draft.tools,
    limits: draft.limits,
  };
}

/** The names of the changed settings that apply only at a workspace's next start. */
export function restartNames(draft: Draft): string[] {
  return (Object.keys(draft.layer) as LayerKey[]).flatMap((key) => {
    const name = NEEDS_RESTART[key];
    return name ? [name] : [];
  });
}
