// SPDX-License-Identifier: AGPL-3.0-or-later
/* eslint-disable svelte/prefer-svelte-reactivity -- the sets here are bookkeeping that no template reads */
// The Identities screens' state: the identities in your order, what Puddle found signed in on this
// computer, what the last check of each credential came to, and what a user does to them (make,
// change, delete, default, order, test, paste a token, sign in). It refetches on
// `identities_changed` and on a resync, and polls slowly as a safety net. A credential's secret is
// never here: a credential is a reference, a check says only whether it reads.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import {
  checkFromLast,
  checkOf,
  signedOutCheck,
  credentialKey,
  describeSource,
  type AccountProfile,
  type Check,
  type Credential,
  type FoundAccounts,
  type GitDefaults,
  type Identity,
  type IdentityRequest,
  type Source,
  moved,
  movedTo,
} from "#lib/identities/model.ts";
import { isIdentitiesChanged } from "#lib/identities/events.ts";
import { sentence } from "#lib/format/sentence.ts";
import { live, type LiveSource } from "./live.svelte.ts";

type StoreApi = Pick<ApiClient, "GET" | "POST" | "PUT" | "DELETE">;

export type Status = "loading" | "ready" | "failed";
export type Result<T = undefined> =
  | ({ ok: true } & ([T] extends [undefined] ? object : { value: T }))
  | { ok: false; message: string };

/** What a sign-in shows the user. */
export interface SignInStart {
  code: string | null;
  url: string | null;
}

export interface IdentitiesDeps {
  api?: StoreApi;
  source?: LiveSource;
  pollMs?: number;
}

const DOWN = "Puddle's service isn't answering.";

export class IdentitiesStore {
  identities = $state.raw<Identity[]>([]);
  status = $state<Status>("loading");
  /** What the last check of each credential came to, by `credentialKey`. */
  checks = $state.raw<Record<string, Check>>({});
  /** The accounts found signed in on this computer; `null` until asked. */
  found = $state.raw<FoundAccounts | null>(null);
  foundStatus = $state<Status>("loading");
  /** The default of the two "only listed" switches for new workspaces; `null` until read. */
  gitDefaults = $state.raw<GitDefaults | null>(null);

  readonly #api: StoreApi;
  readonly #source: LiveSource | undefined;
  readonly #pollMs: number;
  /** Counts changes made through this store, which a read that started earlier must not undo. */
  #writes = 0;
  readonly #readable = new Set<(description: string) => void>();
  /** Lines naming the sources a workspace could not read (`credential_sign_in_needed`), until they read. */
  signedOutLines = $state.raw<ReadonlySet<string>>(new Set());

  constructor(deps: IdentitiesDeps = {}) {
    this.#api = deps.api ?? defaultApi;
    this.#source = deps.source;
    this.#pollMs = deps.pollMs ?? 60_000;
  }

  /** Reads the identities and the switch defaults; never throws. */
  async refresh(): Promise<void> {
    const writes = this.#writes;
    try {
      const { data } = await this.#api.GET("/api/identities");
      // A change made here while this read was out is newer than the answer: read once more.
      if (data && writes !== this.#writes) return this.refresh();
      if (data) {
        this.identities = data.identities;
        this.status = "ready";
        this.#adoptHostChecks(data.identities);
      } else if (this.status === "loading") {
        this.status = "failed";
      }
    } catch {
      if (this.status === "loading") this.status = "failed";
    }
    try {
      const { data } = await this.#api.GET("/api/identities/git-defaults");
      if (data) this.gitDefaults = data;
    } catch {
      // The defaults stay as last read; the identities' own status carries the failure.
    }
  }

  /** Sets the default of either switch for new workspaces (and every workspace that never set its own). */
  async setGitDefaults(change: {
    only_push_listed?: boolean;
    only_pull_listed?: boolean;
  }): Promise<Result> {
    try {
      const { data, error } = await this.#api.PUT(
        "/api/identities/git-defaults",
        { body: change },
      );
      if (!data) {
        return {
          ok: false,
          message: this.#refused(error, "Puddle couldn't change the default"),
        };
      }
      this.gitDefaults = data;
      return { ok: true };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /** Reads the identities when nothing has yet; a read that already worked is not repeated. */
  async ensureLoaded(): Promise<void> {
    if (this.status !== "ready") await this.refresh();
  }

  byId(id: number): Identity | undefined {
    return this.identities.find((i) => i.id === id);
  }

  /** The identity that has a credential for the source this line names. */
  bySource(description: string): Identity | undefined {
    return this.identities.find((i) =>
      i.credentials.some((c) => describeSource(c.source) === description),
    );
  }

  /**
   * What is known of a credential: a test in flight or just done here, else that a workspace could
   * not read it, else the host's record of its last read (`UNTESTED` before any).
   */
  checkOf(credential: Credential): Check {
    const known = this.checks[credentialKey(credential)];
    if (known && known.state !== "untested") return known;
    if (this.signedOutLines.has(describeSource(credential.source)))
      return signedOutCheck(credential.source);
    return checkFromLast(credential.last_check);
  }

  /**
   * The host's list is newer than what this page remembers of a finished check, so it replaces it
   * (a test in flight stays); a credential the host last read fine no longer needs a sign-in line.
   */
  #adoptHostChecks(identities: readonly Identity[]): void {
    const kept = Object.entries(this.checks).filter(
      ([, check]) => check.state === "checking",
    );
    if (kept.length !== Object.keys(this.checks).length) {
      this.checks = Object.fromEntries(kept);
    }
    for (const identity of identities) {
      for (const credential of identity.credentials) {
        if (credential.last_check?.readable) {
          this.#nowReadable(credential.source);
        }
      }
    }
  }

  #setCheck(credential: Credential, check: Check): void {
    this.checks = { ...this.checks, [credentialKey(credential)]: check };
  }

  #refused(error: { message?: string } | undefined, fallback: string): string {
    return sentence(error?.message ?? fallback);
  }

  /** Puts an identity in the list: in place when a refresh already listed it, else last. */
  #put(identity: Identity): void {
    this.#writes += 1;
    this.identities = this.identities.some((i) => i.id === identity.id)
      ? this.identities.map((i) => (i.id === identity.id ? identity : i))
      : [...this.identities, identity];
  }

  /** Makes an identity, last in the order. */
  async create(request: IdentityRequest): Promise<Result<Identity>> {
    try {
      const { data, error } = await this.#api.POST("/api/identities", {
        body: request,
      });
      if (!data) {
        return {
          ok: false,
          message: this.#refused(error, "Puddle refused the identity"),
        };
      }
      this.#put(data);
      return { ok: true, value: data };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /** Replaces an identity's label, author and credentials. */
  async update(
    id: number,
    request: IdentityRequest,
  ): Promise<Result<Identity>> {
    try {
      const { data, error } = await this.#api.PUT("/api/identities/{id}", {
        params: { path: { id } },
        body: request,
      });
      if (!data) {
        return {
          ok: false,
          message: this.#refused(error, "Puddle refused the change"),
        };
      }
      this.#writes += 1;
      this.identities = this.identities.map((i) => (i.id === id ? data : i));
      this.#dropGoneLines();
      return { ok: true, value: data };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /** Deletes an identity; the answer lists the workspaces it left. A missing one counts as deleted. */
  async remove(id: number): Promise<Result<string[]>> {
    try {
      const { data, response } = await this.#api.DELETE(
        "/api/identities/{id}",
        {
          params: { path: { id } },
        },
      );
      if (!data && response.status !== 404) {
        return { ok: false, message: "Puddle couldn't delete that identity." };
      }
      this.#writes += 1;
      this.identities = this.identities.filter((i) => i.id !== id);
      this.#dropGoneLines();
      return { ok: true, value: data?.detached_from ?? [] };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  async makeDefault(id: number): Promise<Result> {
    try {
      const { data, error } = await this.#api.PUT(
        "/api/identities/{id}/default",
        { params: { path: { id } } },
      );
      if (!data) {
        return {
          ok: false,
          message: this.#refused(error, "Puddle couldn't change the default"),
        };
      }
      this.#writes += 1;
      await this.refresh();
      return { ok: true };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  #moves: Promise<unknown> = Promise.resolve();

  /** Runs one reorder after the ones before it, built from the list their answers left. */
  #queued(build: (ids: number[]) => number[]): Promise<Result> {
    const run = this.#moves.then(() =>
      this.reorder(build(this.identities.map((i) => i.id))),
    );
    this.#moves = run;
    return run;
  }

  /** Moves one identity a step; two quick clicks both count. */
  move(id: number, by: -1 | 1): Promise<Result> {
    return this.#queued((ids) => moved(ids, id, by));
  }

  /** Moves one identity to where another sits. */
  moveTo(id: number, target: number): Promise<Result> {
    return this.#queued((ids) => movedTo(ids, id, target));
  }

  /** Puts the identities in this order (every id once). */
  async reorder(ids: number[]): Promise<Result> {
    try {
      const { data, error } = await this.#api.PUT("/api/identities/order", {
        body: { ids },
      });
      if (!data) {
        return {
          ok: false,
          message: this.#refused(error, "Puddle couldn't change the order"),
        };
      }
      this.#writes += 1;
      this.identities = data.identities;
      return { ok: true };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /** Looks for accounts already signed in on this computer. */
  async loadFound(): Promise<void> {
    this.foundStatus = "loading";
    try {
      const { data } = await this.#api.GET("/api/credentials/found");
      if (data) {
        this.found = data;
        this.foundStatus = "ready";
      } else {
        this.foundStatus = "failed";
      }
    } catch {
      this.foundStatus = "failed";
    }
  }

  /** Reads a source once and says whether it worked; never the value. */
  async checkSource(source: Source): Promise<Check> {
    try {
      const { data, error } = await this.#api.POST("/api/credentials/check", {
        body: { source },
      });
      if (!data) {
        return {
          state: "problem",
          message: this.#refused(error, "Puddle couldn't check it"),
          needsSignIn: false,
        };
      }
      return checkOf(data);
    } catch {
      return { state: "problem", message: DOWN, needsSignIn: false };
    }
  }

  /** Asks the Git host who a credential's account is; the answer may carry its own problem. */
  async profileOf(source: Source): Promise<Result<AccountProfile>> {
    try {
      const { data, error } = await this.#api.POST("/api/credentials/profile", {
        body: { source },
      });
      if (!data) {
        return {
          ok: false,
          message: this.#refused(error, "Puddle couldn't look up the account"),
        };
      }
      return { ok: true, value: data };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /**
   * Tests one credential and remembers the answer. The credential store only says a token is
   * there; with `identity` (the id of the identity that holds it) a readable credential is then
   * tried on its Git host too, so a token the host refuses shows as a problem.
   */
  async check(credential: Credential, identity?: Identity): Promise<Check> {
    this.#setCheck(credential, { state: "checking" });
    let read = await this.checkSource(credential.source);
    if (read.state === "ok" && identity) {
      read = (await this.#askHost(credential, identity)) ?? read;
    }
    const result: Check = {
      ...read,
      seen: { at: Date.now(), by: "test" },
    } as Check;
    this.#setCheck(credential, result);
    if (result.state === "ok") this.#nowReadable(credential.source);
    return result;
  }

  /**
   * What the Git host says of a credential's token: a problem when its list cannot be read,
   * `null` when it can or the host could not be asked (the store's answer stands).
   */
  async #askHost(
    credential: Credential,
    identity: Identity,
  ): Promise<Check | null> {
    const at = identity.credentials.indexOf(credential);
    try {
      const { data } = await this.#api.POST("/api/repos/refresh", {
        body: { identity_id: identity.id },
      });
      const problem = data?.sources.find(
        (s) => s.credential === at && s.problem !== null,
      )?.problem;
      if (!problem) return null;
      return {
        state: "problem",
        message: problem.message,
        needsSignIn: problem.needs_sign_in,
      };
    } catch {
      return null;
    }
  }

  /** Tests every credential of the identities, one after another. */
  async checkAll(
    identities: readonly Identity[] = this.identities,
  ): Promise<void> {
    for (const identity of identities) {
      for (const credential of identity.credentials) {
        await this.check(credential, identity);
      }
    }
  }

  /**
   * A sign-in line whose credential no identity carries any more (an edit replaced a rejected
   * pasted token, or the identity was deleted) has nothing left to fix: it goes, and so does its notice.
   */
  #dropGoneLines(): void {
    const carried = new Set(
      this.identities.flatMap((i) =>
        i.credentials.map((c) => describeSource(c.source)),
      ),
    );
    for (const line of this.signedOutLines) {
      if (carried.has(line)) continue;
      const next = new Set(this.signedOutLines);
      next.delete(line);
      this.signedOutLines = next;
      for (const listener of this.#readable) listener(line);
    }
  }

  #nowReadable(source: Source): void {
    const description = describeSource(source);
    if (this.signedOutLines.has(description)) {
      const next = new Set(this.signedOutLines);
      next.delete(description);
      this.signedOutLines = next;
    }
    for (const listener of this.#readable) listener(description);
  }

  /** Tells `listener` when a credential reads again (its sign-in notice can go); returns the way to stop. */
  onReadable(listener: (description: string) => void): () => void {
    this.#readable.add(listener);
    return () => {
      this.#readable.delete(listener);
    };
  }

  /** A workspace could not read a credential: the screens show "Sign in needed" until it reads. */
  markSignedOut(description: string): void {
    this.signedOutLines = new Set([...this.signedOutLines, description]);
    const stale = Object.keys(this.checks).filter((k) =>
      k.endsWith(`|${description}`),
    );
    if (stale.length > 0) {
      const next = { ...this.checks };
      for (const key of stale) delete next[key];
      this.checks = next;
    }
  }

  /** Keeps a pasted token in the operating system's store; the answer is the source to use. */
  async storeToken(
    host: string,
    org: string | null,
    token: string,
  ): Promise<Result<Source>> {
    try {
      const { data, error } = await this.#api.POST("/api/credentials/stored", {
        body: { host, org, token },
      });
      if (!data) {
        return {
          ok: false,
          message: this.#refused(error, "Puddle couldn't keep the token"),
        };
      }
      return { ok: true, value: data.source };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /**
   * Removes a pasted token that never reached an identity (a cancelled dialog, a replaced
   * credential); never throws, since a token left behind is only an unused entry. Deleting an
   * identity does not call this: the host removes the tokens no other identity or secret reads.
   */
  async forgetToken(source: Source): Promise<void> {
    if (source.kind !== "stored") return;
    try {
      await this.#api.DELETE("/api/credentials/stored/{id}", {
        params: { path: { id: source.id } },
      });
    } catch {
      // The entry stays in the credential store, unreferenced; the host's sweep at the next start removes it.
    }
  }

  /** Starts a sign-in the user finishes outside Puddle (a code at an address, or the helper's own window). */
  async signIn(source: Source): Promise<Result<SignInStart>> {
    try {
      const { data, error } = await this.#api.POST("/api/credentials/sign-in", {
        body: { source },
      });
      if (!data) {
        return {
          ok: false,
          message: this.#refused(error, "Puddle couldn't start the sign-in"),
        };
      }
      return { ok: true, value: { code: data.code, url: data.url } };
    } catch {
      return { ok: false, message: DOWN };
    }
  }

  /** Starts listening and polling; returns the function that stops both. */
  start(): () => void {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const unsubscribe = this.#source?.subscribe({
      event: (event) => {
        if (isIdentitiesChanged(event)) void this.refresh();
      },
      resync: () => void this.refresh(),
    });
    const tick = () => {
      timer = setTimeout(() => {
        if (stopped) return;
        void this.refresh().finally(tick);
      }, this.#pollMs);
    };
    void this.refresh().finally(() => {
      if (!stopped) tick();
    });
    return () => {
      stopped = true;
      clearTimeout(timer);
      unsubscribe?.();
    };
  }
}

export const identities = new IdentitiesStore({ source: live });
