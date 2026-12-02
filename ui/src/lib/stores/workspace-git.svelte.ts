// SPDX-License-Identifier: AGPL-3.0-or-later
// One workspace's Git settings, for its Git tab: the identities it has in order, its repository
// table with a Pull and a Push toggle per repository, and the two "only listed" switches. Every
// change is saved at once; the page refetches on `workspace_git_changed` (also when an identity it
// has changes) and on a resync.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import type { components } from "#lib/api/schema.d.ts";
import type { PushBlock } from "#lib/repos/model.ts";
import {
  isIdentitiesChanged,
  isWorkspaceGitChanged,
} from "#lib/identities/events.ts";
import { sentence } from "#lib/format/sentence.ts";
import { workspaces } from "./workspaces.svelte.ts";
import type { LiveSource } from "./live.svelte.ts";
import { live } from "./live.svelte.ts";
import type { Result } from "./identities.svelte.ts";
import { moved } from "#lib/identities/model.ts";

export type WorkspaceGit = components["schemas"]["WorkspaceGitView"];
export type RepoRow = components["schemas"]["GitRepoView"];
export type NewRepo = components["schemas"]["GitRepoRequest"];

type StoreApi = Pick<ApiClient, "GET" | "POST" | "PUT" | "DELETE">;
export type Status = "loading" | "ready" | "failed";

const DOWN = "Puddle's service isn't answering.";

export class WorkspaceGitStore {
  git = $state.raw<WorkspaceGit | null>(null);
  status = $state<Status>("loading");
  #id = "";
  /** Calls to `load` in order, so a slow answer never overwrites a newer one. */
  #ticket = 0;
  /** The identity changes in order: each one is built from the answer to the one before. */
  #identityTail: Promise<unknown> = Promise.resolve();
  readonly #api: StoreApi;
  readonly #source: LiveSource | undefined;
  readonly #refreshWorkspaces: () => Promise<void>;

  constructor(
    api: StoreApi = defaultApi,
    source: LiveSource | undefined = live,
    refreshWorkspaces: () => Promise<void> = () => workspaces.refresh(),
  ) {
    this.#api = api;
    this.#source = source;
    this.#refreshWorkspaces = refreshWorkspaces;
  }

  /** Reads the workspace's Git settings. `quiet` keeps the page as it is while it does. */
  async load(id: string, quiet = false): Promise<void> {
    this.#id = id;
    if (!quiet) this.status = "loading";
    const ticket = ++this.#ticket;
    try {
      const { data } = await this.#api.GET("/api/workspaces/{id}/git", {
        params: { path: { id } },
      });
      if (ticket !== this.#ticket) return;
      if (data) {
        this.git = data;
        this.status = "ready";
      } else if (!quiet) {
        this.status = "failed";
      }
    } catch {
      if (ticket === this.#ticket && !quiet) this.status = "failed";
    }
  }

  /** Reads workspace `id` now and keeps it current; returns the function that stops listening. */
  start(id: string): () => void {
    void this.load(id);
    const unsubscribe = this.#source?.subscribe({
      event: (event) => {
        if (isWorkspaceGitChanged(event, id) || isIdentitiesChanged(event)) {
          void this.load(id, true);
        }
      },
      resync: () => void this.load(id, true),
    });
    return () => unsubscribe?.();
  }

  async #send<T>(
    run: () => Promise<{ data?: T; error?: { message?: string } }>,
    fallback: string,
    apply: (data: T) => void | Promise<void>,
  ): Promise<Result> {
    const id = this.#id;
    try {
      const { data, error } = await run();
      if (data === undefined) {
        return { ok: false, message: sentence(error?.message ?? fallback) };
      }
      // The page moved to another workspace meanwhile: this answer is not for what it shows.
      if (id !== this.#id) return { ok: true };
      await apply(data);
      return { ok: true };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  #path() {
    return { params: { path: { id: this.#id } } };
  }

  #inOrder<T>(run: () => Promise<T>): Promise<T> {
    const next = this.#identityTail.then(run);
    this.#identityTail = next.catch(() => {});
    return next;
  }

  /** Moves an identity one place up or down, from the order as it is when the change gets its turn. */
  moveIdentity(identity: number, by: -1 | 1): Promise<Result> {
    return this.#inOrder(() =>
      this.setIdentities(
        moved(this.git?.identities.map((i) => i.id) ?? [], identity, by),
      ),
    );
  }

  /** Puts the identities of the workspace in this order (every one once). */
  setIdentities(ids: number[]): Promise<Result> {
    return this.#send(
      () =>
        this.#api.PUT("/api/workspaces/{id}/identities", {
          ...this.#path(),
          body: { ids },
        }),
      "Puddle refused the change",
      (git) => {
        this.git = git;
      },
    );
  }

  /** Adds an identity, last in the order. */
  attach(identity: number): Promise<Result> {
    return this.#inOrder(() => this.#attach(identity));
  }

  #attach(identity: number): Promise<Result> {
    return this.#send(
      () =>
        this.#api.POST("/api/workspaces/{id}/identities", {
          ...this.#path(),
          body: { identity },
        }),
      "Puddle refused the identity",
      (git) => {
        this.git = git;
      },
    );
  }

  /** Takes an identity off the workspace. */
  detach(identity: number): Promise<Result> {
    return this.#inOrder(() => this.#detach(identity));
  }

  async #detach(identity: number): Promise<Result> {
    const id = this.#id;
    try {
      const { data, error } = await this.#api.DELETE(
        "/api/workspaces/{id}/identities/{identity}",
        { params: { path: { id, identity } } },
      );
      if (!data) {
        return {
          ok: false,
          message: sentence(
            error?.message ?? "Puddle couldn't remove the identity",
          ),
        };
      }
      if (id === this.#id) this.git = data;
      return { ok: true };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /**
   * Sets "only push to allowed repositories" and/or "only pull from allowed repositories", or sends one back to
   * following the default for new workspaces.
   */
  setSwitches(switches: {
    only_push_listed?: boolean;
    only_pull_listed?: boolean;
    use_default_push?: boolean;
    use_default_pull?: boolean;
  }): Promise<Result> {
    return this.#send(
      () =>
        this.#api.PUT("/api/workspaces/{id}/git/switches", {
          ...this.#path(),
          body: switches,
        }),
      "Puddle refused the switch",
      (git) => {
        this.git = git;
      },
    );
  }

  /** Lists a repository. */
  addRepo(repo: NewRepo): Promise<Result> {
    return this.#send(
      () =>
        this.#api.POST("/api/workspaces/{id}/git/repos", {
          ...this.#path(),
          body: repo,
        }),
      "Puddle refused the repository",
      () => this.load(this.#id, true),
    );
  }

  /**
   * Adds a repository to the running workspace and clones it now: the workspace's own list (its
   * Repositories section) and the table both get it. The workspace is busy cloning until it ends.
   */
  cloneRepo(repo: {
    url: string;
    pull: boolean;
    push: boolean;
    push_block?: PushBlock | null;
  }): Promise<Result> {
    return this.#send(
      () =>
        this.#api.POST("/api/workspaces/{id}/repositories", {
          ...this.#path(),
          body: { kind: "clone", ...repo },
        }),
      "Puddle refused to clone the repository",
      async () => {
        await this.#refreshWorkspaces();
        await this.load(this.#id, true);
      },
    );
  }

  /** Sets a row's Pull and Push toggles. */
  setToggles(row: RepoRow, pull: boolean, push: boolean): Promise<Result> {
    return this.#send(
      () =>
        this.#api.PUT("/api/workspaces/{id}/git/repos/{repo}", {
          params: { path: { id: this.#id, repo: row.id } },
          body: { pull, push },
        }),
      "Puddle refused the change",
      (updated) => {
        if (this.git) {
          this.git = {
            ...this.git,
            repos: this.git.repos.map((r) => (r.id === row.id ? updated : r)),
          };
        }
      },
    );
  }

  /** Removes a row. A row that is already gone counts as removed. */
  async removeRepo(row: RepoRow): Promise<Result> {
    const id = this.#id;
    try {
      const { response } = await this.#api.DELETE(
        "/api/workspaces/{id}/git/repos/{repo}",
        { params: { path: { id, repo: row.id } } },
      );
      if (!response.ok && response.status !== 404) {
        return { ok: false, message: "Puddle couldn't remove the repository." };
      }
      if (this.git && id === this.#id) {
        this.git = {
          ...this.git,
          repos: this.git.repos.filter((r) => r.id !== row.id),
        };
      }
      return { ok: true };
    } catch {
      return { ok: false, message: DOWN };
    }
  }
}
