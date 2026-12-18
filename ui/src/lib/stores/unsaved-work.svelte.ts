// SPDX-License-Identifier: AGPL-3.0-or-later
// What each checkout of a running workspace holds that is not saved, read from the same check
// the delete dialog shows. It reads when asked (the page opening, the Refresh button) and never
// on a timer: the check looks inside the workspace and takes a moment.
import { workspaces } from "./workspaces.svelte.ts";
import { unsavedByDirectory, type Unsaved } from "#lib/workspaces/checkouts.ts";

export type UnsavedStatus = "idle" | "checking" | "failed";

type Check = (id: string) => ReturnType<typeof workspaces.checkDelete>;

export class UnsavedWorkStore {
  /** By checkout directory; empty until a check has answered. */
  byDirectory = $state.raw<Record<string, Unsaved>>({});
  status = $state<UnsavedStatus>("idle");
  /** Why the last check failed, or what it could not look at. */
  problem = $state<string | null>(null);
  /** Calls in order, so a slow answer never replaces a newer one. */
  #ticket = 0;
  readonly #check: Check;

  constructor(check: Check = (id) => workspaces.checkDelete(id)) {
    this.#check = check;
  }

  /** Runs the check for workspace `id`. Keeps the last answer on screen while it runs. */
  async refresh(id: string): Promise<void> {
    const ticket = ++this.#ticket;
    this.status = "checking";
    const result = await this.#check(id);
    if (ticket !== this.#ticket) return;
    if (result.ok) {
      this.byDirectory = unsavedByDirectory(result.value);
      this.problem = result.value.errors.length
        ? result.value.errors.join(" ")
        : null;
      this.status = "idle";
    } else {
      this.problem = result.message;
      this.status = "failed";
    }
  }

  /** Forgets the answer: the workspace stopped, so it no longer describes the disk. */
  clear(): void {
    this.#ticket++;
    this.byDirectory = {};
    this.problem = null;
    this.status = "idle";
  }
}
