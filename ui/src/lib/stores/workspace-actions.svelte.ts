// SPDX-License-Identifier: AGPL-3.0-or-later
// What a click on a workspace does, shared by the list and the detail page: start, stop,
// reclaim, connect (the "how do you want to connect" step, with the direct-SSH switch and its
// trust text), delete (with the check of what would be lost) and the way to the New workspace screen. The dialogs themselves are drawn by
// `WorkspaceDialogs.svelte`, which reads the state here.
import { goto } from "$app/navigation";
import {
  workspaces as defaultStore,
  type Settled,
  type WorkspaceStore,
} from "./workspaces.svelte.ts";
import type { PushBlock } from "#lib/repos/model.ts";
import { toasts as defaultToasts, type ToastQueue } from "./toasts.svelte.ts";
import { readRemoved, type Removed } from "#lib/workspaces/removed.ts";
import {
  operationLabel,
  isDown,
  scratchName,
  type DeleteCheck,
  type Workspace,
} from "#lib/workspaces/model.ts";

export interface DeleteState {
  workspace: Workspace;
  check: DeleteCheck;
  /** What Puddle removes from its own records besides the disk; `null` when it could not be counted. */
  removes: Removed | null;
  /** The workspace was running when asked: confirming stops it first (the API refuses to delete a running one). */
  stopsFirst: boolean;
  /** The stop that comes first is in progress. */
  stopping: boolean;
  /** A delete request is in flight. */
  working: boolean;
  /** Why the last delete request failed, when it did (a changed workspace shows the new list). */
  error: string | null;
}

type Toasts = Pick<ToastQueue, "push">;
type Store = Pick<
  WorkspaceStore,
  | "startWorkspace"
  | "stopWorkspace"
  | "reclaim"
  | "resetRootDisk"
  | "growRootDisk"
  | "rename"
  | "attach"
  | "setDirectSsh"
  | "checkDelete"
  | "remove"
  | "refresh"
  | "dismissProgress"
  | "byId"
  | "progress"
  | "create"
  | "list"
>;

/** How long a stop that comes before a delete may take, and how often it is looked at. */
export interface StopWait {
  limitMs: number;
  pollMs: number;
}
const DEFAULT_STOP_WAIT: StopWait = { limitMs: 60_000, pollMs: 250 };

const DONE_WORDS: Record<string, (label: string) => string> = {
  creating: (name) => `Created ${name}.`,
  starting: (name) => `${name} is running.`,
  stopping: (name) => `Stopped ${name}.`,
  reclaiming: (name) => `Reclaimed free space on ${name}.`,
  resetting_root_disk: (name) =>
    `Reset the root disk of ${name}; it is made again at the next start.`,
  growing_root_disk: (name) => `Made the root disk of ${name} bigger.`,
  cloning: (name) => `Cloned a repository into ${name}.`,
  deleting: (name) => `Deleted ${name}.`,
};

/** The toast for a finished operation. */
export function settledMessage(settled: Settled): string {
  if (settled.failed) {
    const what = settled.operation
      ? `${operationLabel(settled.operation)} ${settled.label} failed`
      : `Something went wrong with ${settled.label}`;
    return settled.detail ? `${what}: ${settled.detail}` : `${what}.`;
  }
  return (DONE_WORDS[settled.operation ?? ""] ?? ((n) => `${n}: done.`))(
    settled.label,
  );
}

/** How each way of opening is named in a toast. */
const EDITOR_WORDS = {
  browser: { where: "isolated VS Code", what: "isolated VS Code" },
  desktop: { where: "VS Code", what: "VS Code" },
} as const;

export class WorkspaceActions {
  /** The workspace the connect step is open for (a snapshot: read live data by its id). */
  connectFor = $state.raw<Workspace | null>(null);
  connectOpen = $state(false);
  /** The workspace whose direct-SSH trust text is being asked. */
  trustFor = $state.raw<Workspace | null>(null);
  trustOpen = $state(false);
  /** The trust text was asked from the connect step, which closes while it is shown. */
  #backToConnect = false;
  /** The workspace the rename dialog is open for (a snapshot: read live data by its id). */
  renaming = $state.raw<Workspace | null>(null);
  renameOpen = $state(false);
  deleting = $state.raw<DeleteState | null>(null);
  deleteOpen = $state(false);
  /** The workspace whose delete check is being read. */
  checking = $state<string | null>(null);

  readonly #store: Store;
  readonly #toasts: Toasts;
  readonly #stopWait: StopWait;

  readonly #removed: (name: string) => Promise<Removed | null>;
  /** Where a link the host could not open itself is followed: this page's own location. */
  readonly #location: Pick<Location, "assign">;

  constructor(
    store: Store = defaultStore,
    toasts: Toasts = defaultToasts,
    removed: (name: string) => Promise<Removed | null> = readRemoved,
    location: Pick<Location, "assign"> = window.location,
    stopWait: StopWait = DEFAULT_STOP_WAIT,
  ) {
    this.#stopWait = stopWait;
    this.#store = store;
    this.#toasts = toasts;
    this.#removed = removed;
    this.#location = location;
  }

  #fail(message: string): void {
    this.#toasts.push(message, { tone: "error", ms: 8000 });
  }

  /** The toast for an operation's end; the store calls it. */
  settled = (settled: Settled): void => {
    this.#toasts.push(settledMessage(settled), {
      tone: settled.failed ? "error" : "info",
      ms: settled.failed ? 8000 : 5000,
    });
  };

  /** The New workspace screen, with a repository filled in when one is given. */
  /** Makes a `scratch-N` workspace with no repository and the default image and resources, and opens it. */
  createScratch = async (): Promise<void> => {
    const result = await this.#store.create({
      name: scratchName(this.#store.list),
      repositories: [],
    });
    if (!result.ok) {
      this.#fail(`Could not create a scratch workspace: ${result.message}`);
      return;
    }
    void goto(`/workspaces/${encodeURIComponent(result.value.id)}`);
  };

  openCreate = (from?: {
    url: string;
    identity: number | null;
    pushBlock?: PushBlock | null;
  }): void => {
    const query = from
      ? `?url=${encodeURIComponent(from.url)}${from.identity === null ? "" : `&identity=${from.identity}`}${from.pushBlock ? `&push_block=${from.pushBlock}` : ""}`
      : "";
    void goto(`/workspaces/new${query}`);
  };

  start = async (w: Workspace): Promise<void> => {
    const result = await this.#store.startWorkspace(w.id);
    if (!result.ok) this.#fail(result.message);
  };

  stop = async (w: Workspace): Promise<void> => {
    const result = await this.#store.stopWorkspace(w.id);
    if (!result.ok) this.#fail(result.message);
  };

  reclaim = async (w: Workspace): Promise<void> => {
    const result = await this.#store.reclaim(w.id);
    if (!result.ok) this.#fail(result.message);
  };

  resetRootDisk = async (w: Workspace): Promise<void> => {
    const result = await this.#store.resetRootDisk(w.id);
    if (!result.ok) this.#fail(result.message);
  };

  /**
   * Makes the root disk `gib` GiB big. Returns the refusal as text for the dialog, or `null` when
   * Puddle took it (the workspace is then busy and the finished toast follows).
   */
  growRootDisk = async (w: Workspace, gib: number): Promise<string | null> => {
    const result = await this.#store.growRootDisk(w.id, gib * 1024);
    return result.ok ? null : result.message;
  };

  openRename = (w: Workspace): void => {
    this.renaming = w;
    this.renameOpen = true;
  };

  /**
   * Renames to what the user typed; the same name again changes nothing. Returns the refusal as
   * text for the dialog, or `null` when it went through.
   */
  submitRename = async (w: Workspace, text: string): Promise<string | null> => {
    const shown = text.trim();
    if (shown === w.name) return null;
    const result = await this.#store.rename(w.id, shown);
    if (!result.ok) return result.message;
    this.#toasts.push(`Renamed to ${result.value.name}.`);
    return null;
  };

  /** Opens the connect step. */
  connect = (w: Workspace): void => {
    this.connectFor = w;
    this.connectOpen = true;
  };

  /** The switch in the connect step or the settings: off at once, on after the trust text. */
  requestDirectSsh = (w: Workspace, on: boolean, fromConnect = false): void => {
    if (on) {
      this.trustFor = w;
      this.trustOpen = true;
      // One dialog at a time: the connect step comes back once the question is answered.
      this.#backToConnect = fromConnect;
      if (fromConnect) this.connectOpen = false;
      return;
    }
    void this.#setDirectSsh(w, false);
  };

  confirmTrust = (): void => {
    const w = this.trustFor;
    this.trustFor = null;
    if (w) void this.#setDirectSsh(w, true);
    this.#reopenConnect();
  };

  /** The trust text was cancelled (or closed): nothing changes. */
  cancelTrust = (): void => {
    if (!this.trustFor) return; // already answered
    this.trustFor = null;
    this.#reopenConnect();
  };

  #reopenConnect(): void {
    if (this.#backToConnect) this.connectOpen = true;
    this.#backToConnect = false;
  }

  async #setDirectSsh(w: Workspace, on: boolean): Promise<void> {
    const result = await this.#store.setDirectSsh(w.id, on);
    if (!result.ok) {
      this.#fail(result.message);
      return;
    }
    this.#toasts.push(
      on
        ? `Direct SSH is on for ${w.name}: it is trusted now.`
        : `Direct SSH is off for ${w.name}.`,
    );
  }

  /** Opens the browser editor's window; it needs no direct SSH. */
  openBrowser = (w: Workspace): void => {
    void this.#open(w, "browser");
  };

  /** Opens desktop VS Code; the connect step only offers it while direct SSH is on. */
  openDesktop = (w: Workspace): void => {
    void this.#open(w, "desktop");
  };

  async #open(w: Workspace, mode: "browser" | "desktop"): Promise<void> {
    const words = EDITOR_WORDS[mode];
    const result = await this.#store.attach(w.id, mode);
    if (!result.ok) {
      this.#fail(result.message);
      return;
    }
    const { opened, message, open_uri } = result.value;
    if (opened) {
      this.#toasts.push(`Opening ${w.name} in ${words.where}.`);
    } else if (mode === "desktop" && open_uri) {
      // The host opened nothing (a server with no desktop, reached from another computer): this
      // computer's VS Code takes the link, if it has the remote extension and an entry for the host.
      this.#toasts.push(`Opening ${w.name} in VS Code on this computer.`);
      this.#location.assign(open_uri);
    } else {
      this.#fail(
        message ?? `Puddle couldn't open ${words.what} for ${w.name}.`,
      );
    }
  }

  /** Reads what deleting would lose, then asks. */
  askDelete = async (w: Workspace): Promise<void> => {
    if (this.checking !== null) return;
    this.checking = w.id;
    const result = await this.#store.checkDelete(w.id);
    // `checking` stays set until the dialog state is complete: a second ask meanwhile would
    // otherwise start, and the later answer would replace this workspace's dialog.
    if (!result.ok) {
      this.checking = null;
      this.#fail(result.message);
      return;
    }
    const removes = await this.#removed(w.id);
    this.checking = null;
    this.deleting = {
      workspace: w,
      check: result.value,
      removes,
      stopsFirst: w.status === "running",
      stopping: false,
      working: false,
      error: null,
    };
    this.deleteOpen = true;
  };

  /** Waits for a stop to end: `null` when the workspace is down, else why it is not. */
  async #waitStopped(id: string, name: string): Promise<string | null> {
    const end = Date.now() + this.#stopWait.limitMs;
    for (;;) {
      const w = this.#store.byId(id);
      if (!w) return `${name} no longer exists.`;
      if (w.busy === null && isDown(w.status)) return null;
      const failed = this.#store.progress[id];
      if (failed?.failed) {
        return failed.detail
          ? `Stopping ${name} failed: ${failed.detail}`
          : `Stopping ${name} failed.`;
      }
      if (Date.now() >= end) {
        return `${name} is still stopping. Wait for it to stop, then delete it.`;
      }
      await new Promise((done) => setTimeout(done, this.#stopWait.pollMs));
    }
  }

  /**
   * A running workspace is stopped first, then what would be lost is read again on the stopped disk.
   * Returns the state to continue with, or `null` when the dialog is left showing why it stopped.
   */
  async #stopFirst(state: DeleteState): Promise<DeleteState | null> {
    const { workspace } = state;
    // A stop that ran past the limit may be over or still going by the next try: ask for a stop only
    // when the workspace is neither down nor stopping.
    const live = this.#store.byId(workspace.id);
    const asked =
      !live || live.busy === "stopping" || isDown(live.status)
        ? null
        : await this.#store.stopWorkspace(workspace.id);
    const why =
      asked && !asked.ok
        ? asked.message
        : await this.#waitStopped(workspace.id, workspace.name);
    if (why !== null) {
      this.deleting = { ...state, stopping: false, working: false, error: why };
      return null;
    }
    const again = await this.#store.checkDelete(workspace.id);
    if (!again.ok) {
      this.deleting = {
        ...state,
        stopsFirst: false,
        stopping: false,
        working: false,
        error: `${workspace.name} is stopped, but Puddle couldn't check it for unsaved work: ${again.message}`,
      };
      return null;
    }
    const next = {
      ...state,
      check: again.value,
      stopsFirst: false,
      stopping: false,
    };
    if (again.value.fingerprint !== state.check.fingerprint) {
      this.deleting = {
        ...next,
        removes: await this.#removed(workspace.id),
        working: false,
        error: `${workspace.name} is stopped and the list changed. Check it, then delete.`,
      };
      return null;
    }
    return next;
  }

  /** Deletes what the user saw listed. If it changed meanwhile, shows the new list instead. */
  confirmDelete = async (): Promise<void> => {
    const state = this.deleting;
    if (!state || state.working) return;
    this.deleting = {
      ...state,
      working: true,
      stopping: state.stopsFirst,
      error: null,
    };
    if (state.stopsFirst) {
      const stopped = await this.#stopFirst(this.deleting);
      if (!stopped) return;
      this.deleting = { ...stopped, working: true, error: null };
      return this.#deleteNow(stopped);
    }
    return this.#deleteNow(state);
  };

  async #deleteNow(state: DeleteState): Promise<void> {
    const result = await this.#store.remove(
      state.workspace.id,
      state.check.fingerprint,
    );
    if (result.ok) {
      this.deleteOpen = false;
      this.#toasts.push(`Deleting ${state.workspace.name}.`);
      return;
    }
    if (result.reason === "gone") {
      this.deleteOpen = false;
      this.#fail(result.message);
      return;
    }
    if (result.reason === "conflict") {
      const again = await this.#store.checkDelete(state.workspace.id);
      if (again.ok) {
        this.deleting = {
          ...state,
          check: again.value,
          removes: await this.#removed(state.workspace.id),
          working: false,
          error: result.message,
        };
        return;
      }
    }
    this.deleting = { ...state, working: false, error: result.message };
  }

  dismissProgress = (w: Workspace): void => {
    this.#store.dismissProgress(w.id);
  };
}

export const workspaceActions = new WorkspaceActions();
