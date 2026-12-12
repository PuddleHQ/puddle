// SPDX-License-Identifier: AGPL-3.0-or-later
// "Sign in to the proxy <host> with your Windows account?": a proxy the network announced asked for
// a sign-in, and Puddle sends nothing identifying the user until they allow it. The waiting hosts
// sit in the inbox; the answers kept are listed in Settings, where one can be removed. The list is
// read again on `proxy_sign_in_asked`, `proxy_sign_in_answers_changed` and on a resync.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import type { components } from "#lib/api/schema.d.ts";
import { live, type LiveSource } from "./live.svelte.ts";
import type { Result } from "./identities.svelte.ts";
import { readFailure, SERVICE_DOWN } from "./read-failure.ts";

export type ProxySignInAnswer = components["schemas"]["ProxySignInAnswerView"];
type Questions = components["schemas"]["ProxySignInQuestions"];
export type Status = "loading" | "ready" | "failed";

type StoreApi = Pick<ApiClient, "GET" | "PUT" | "DELETE">;

const EVENTS = new Set([
  "proxy_sign_in_asked",
  "proxy_sign_in_answers_changed",
]);

/** Whether `event` changes what `GET /api/proxy-sign-in-questions` answers. */
export const isProxySignInEvent = (event: unknown): boolean =>
  typeof event === "object" &&
  event !== null &&
  EVENTS.has(String((event as { type?: unknown }).type));

export class ProxySignInQuestionsStore {
  waiting = $state.raw<string[]>([]);
  answers = $state.raw<ProxySignInAnswer[]>([]);
  status = $state<Status>("loading");
  reason = $state<string | null>(null);
  #ticket = 0;
  readonly #api: StoreApi;
  readonly #source: LiveSource | undefined;
  readonly #onCount: ((count: number) => void) | undefined;

  constructor(
    api: StoreApi = defaultApi,
    source: LiveSource | undefined = live,
    onCount: ((count: number) => void) | undefined = (n) =>
      live.setProxyAsks(n),
  ) {
    this.#api = api;
    this.#source = source;
    this.#onCount = onCount;
  }

  /** Reads the questions and answers. `quiet` keeps the page as it is while it does. */
  async load(quiet = false): Promise<void> {
    if (!quiet) this.status = "loading";
    const ticket = ++this.#ticket;
    try {
      const { data, error, response } = await this.#api.GET(
        "/api/proxy-sign-in-questions",
      );
      if (ticket !== this.#ticket) return;
      if (data) {
        this.#set(data);
      } else if (!quiet) {
        this.status = "failed";
        this.reason = readFailure(error, response);
      }
    } catch {
      if (ticket === this.#ticket && !quiet) {
        this.status = "failed";
        this.reason = SERVICE_DOWN;
      }
    }
  }

  /** Reads the list now and keeps it current; returns the function that stops listening. */
  start(): () => void {
    void this.load();
    const unsubscribe = this.#source?.subscribe({
      event: (event) => {
        if (isProxySignInEvent(event)) void this.load(true);
      },
      resync: () => void this.load(true),
    });
    return () => unsubscribe?.();
  }

  /** Allows or denies signing in to `host`; the answer is kept until it is removed. */
  answer(host: string, allow: boolean): Promise<Result> {
    return this.#change(
      () =>
        this.#api.PUT("/api/proxy-sign-in-questions/{host}", {
          params: { path: { host } },
          body: { allow },
        }),
      `Puddle couldn't keep the answer for ${host}.`,
    );
  }

  /** Removes the answer for `host`: its next sign-in asks again. */
  forget(host: string): Promise<Result> {
    return this.#change(
      () =>
        this.#api.DELETE("/api/proxy-sign-in-questions/{host}", {
          params: { path: { host } },
        }),
      `Puddle couldn't remove the answer for ${host}.`,
    );
  }

  async #change(
    send: () => Promise<{
      data?: Questions;
      error?: { message?: string };
      response: Response;
    }>,
    failed: string,
  ): Promise<Result> {
    try {
      const { data, error, response } = await send();
      if (!data) {
        return {
          ok: false,
          message: `${failed} ${readFailure(error, response)}`,
        };
      }
      ++this.#ticket;
      this.#set(data);
      return { ok: true };
    } catch {
      return { ok: false, message: SERVICE_DOWN };
    }
  }

  #set(data: Questions): void {
    this.waiting = data.waiting;
    this.answers = data.answers;
    this.status = "ready";
    this.reason = null;
    this.#onCount?.(data.waiting.length);
  }
}

export const proxySignInQuestions = new ProxySignInQuestionsStore();
