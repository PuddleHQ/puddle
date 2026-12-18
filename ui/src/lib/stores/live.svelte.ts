// SPDX-License-Identifier: AGPL-3.0-or-later
/* eslint-disable svelte/prefer-svelte-reactivity -- the maps and sets here are bookkeeping that no template reads, so they need no reactivity */
// Shell-level live state: the pending-request count for the nav badge and the document title,
// and how the event stream is doing. Screens that need more subscribe to `eventStream` themselves.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import {
  eventStream,
  type EventStreamOptions,
  type StreamRefusal,
  type StreamState,
} from "#lib/api/sse.ts";
import { readFailure } from "./read-failure.ts";

/** Why the count could not be read. */
export type LiveProblem = "unauthorized" | "unreachable" | "failing";

/** What a screen hears from the shell's one event stream. */
export interface LiveListener {
  event?: (event: unknown) => void;
  /** Events were or may have been missed (`lagged`, reconnect): refetch what the screen shows. */
  resync?: () => void;
}

/** Where a screen subscribes to the shell's stream instead of opening a second connection. */
export interface LiveSource {
  subscribe(listener: LiveListener): () => void;
}

export interface LiveDeps {
  api?: Pick<ApiClient, "GET">;
  events?: (options: EventStreamOptions) => AsyncIterable<unknown>;
  /** Interim refresh while the API has no pending-request events. */
  pollMs?: number;
}

const typeOf = (event: unknown): unknown =>
  typeof event === "object" && event !== null
    ? (event as { type?: unknown }).type
    : undefined;

const isAsksChanged = (event: unknown): boolean =>
  typeOf(event) === "ssh_agent_asks_changed";

const isProxyAsksChanged = (event: unknown): boolean =>
  typeOf(event) === "proxy_sign_in_asked" ||
  typeOf(event) === "proxy_sign_in_answers_changed";

export class LiveState implements LiveSource {
  pending = $state(0);
  /** First-use questions of the SSH agent that wait for an answer; they sit in the inbox too. */
  asks = $state(0);
  /** Proxies that wait for "sign in with your Windows account?"; they sit in the inbox too. */
  proxyAsks = $state(0);
  stream = $state<StreamState>("connecting");
  problem = $state<LiveProblem | null>(null);
  /** For `failing`: what the service answered. */
  problemDetail = $state<string | null>(null);
  /** Why the event stream last failed to connect; `null` while it is connected. */
  streamError = $state<string | null>(null);
  /** What the service said when it refused the stream, with what to do; set while `stream` is `refused`. */
  streamRefusal = $state<StreamRefusal | null>(null);

  readonly #api: Pick<ApiClient, "GET">;
  readonly #events: (options: EventStreamOptions) => AsyncIterable<unknown>;
  readonly #pollMs: number;
  readonly #listeners = new Set<LiveListener>();
  /** Opens the stream again; set while `start` runs. */
  #reopen: (() => void) | null = null;

  /** Counts `setPending` calls, so a read that began before one can tell its answer is older. */
  #told = 0;

  constructor(deps: LiveDeps = {}) {
    this.#api = deps.api ?? defaultApi;
    this.#events = deps.events ?? eventStream;
    this.#pollMs = deps.pollMs ?? 15_000;
  }

  /**
   * Calls every listener. One that throws must not end the stream loop or starve the others: the
   * stream would stay "connected" while nothing reads it.
   */
  #tell(call: (listener: LiveListener) => void): void {
    for (const l of [...this.#listeners]) {
      try {
        call(l);
      } catch {
        // That screen's own problem; the others and the stream carry on.
      }
    }
  }

  /** Screens that show more than the count listen here; returns the function that stops it. */
  subscribe(listener: LiveListener): () => void {
    this.#listeners.add(listener);
    return () => {
      this.#listeners.delete(listener);
    };
  }

  /** A screen that knows the count (the inbox, after a decision) tells the badge at once. */
  setPending(count: number): void {
    this.#told++;
    this.pending = count;
  }

  /** Everything that waits in the inbox: requests, SSH agent and proxy sign-in questions. */
  get open(): number {
    return this.pending + this.asks + this.proxyAsks;
  }

  /** A screen that knows the number of waiting proxy sign-in questions tells the badge at once. */
  setProxyAsks(count: number): void {
    this.proxyAsks = count;
  }

  /** Reads the number of waiting proxy sign-in questions. A failure leaves the count as it was. */
  async refreshProxyAsks(): Promise<void> {
    try {
      const { data } = await this.#api.GET("/api/proxy-sign-in-questions");
      if (data) this.proxyAsks = data.waiting.length;
    } catch {
      // As for the SSH agent questions: the pending count carries the connection problem.
    }
  }

  /** A screen that knows the number of waiting SSH agent questions tells the badge at once. */
  setAsks(count: number): void {
    this.asks = count;
  }

  /** Reads the number of waiting SSH agent questions. A failure leaves the count as it was. */
  async refreshAsks(): Promise<void> {
    try {
      const { data } = await this.#api.GET("/api/ssh-agent-asks");
      if (data) this.asks = data.asks.length;
    } catch {
      // The pending count carries the connection problem; this one only adds to the badge.
    }
  }

  /** Reads the open-request count. Never throws: a failure sets `problem`. */
  async refresh(): Promise<void> {
    const told = this.#told;
    try {
      const { data, error, response } = await this.#api.GET("/api/pending");
      if (data) {
        const recovered = this.problem !== null;
        // A screen that set the count while this read was out knows better than the read does.
        if (this.#told === told) this.pending = data.requests.length;
        void this.refreshAsks();
        void this.refreshProxyAsks();
        this.problem = null;
        this.problemDetail = null;
        // The service failed this app too and answers again (a restart, a key handover): the
        // stream stopped after a refusal, so it is opened anew. A key refused on the stream
        // alone, with the poll answering all along, stays refused.
        if (recovered && this.stream === "refused") this.#reopen?.();
      } else if (response.status === 401) {
        this.problem = "unauthorized";
      } else {
        this.problem = "failing";
        this.problemDetail = readFailure(error, response);
      }
    } catch {
      this.problem = "unreachable";
    }
  }

  /**
   * Opens a refused stream anew. The session got a new token after the refusal (the old one
   * ran out), so the poll never failed and would never reopen it.
   */
  reopenStream(): void {
    if (this.stream === "refused") this.#reopen?.();
  }

  /** Starts the stream and the poll; returns the function that stops both. */
  start(): () => void {
    const controller = new AbortController();
    let streaming: AbortController | null = null;
    const open = () => {
      streaming?.abort();
      const own = new AbortController();
      streaming = own;
      controller.signal.addEventListener("abort", () => own.abort(), {
        once: true,
      });
      this.stream = "connecting";
      void (async () => {
        const stream = this.#events({
          signal: own.signal,
          onState: (state) => {
            if (own.signal.aborted) return;
            this.stream = state;
            if (state === "connected") {
              this.streamError = null;
              this.streamRefusal = null;
            }
          },
          onRefused: (refusal) => {
            if (!own.signal.aborted) this.streamRefusal = refusal;
          },
          onError: (reason) => {
            if (!own.signal.aborted) this.streamError = reason;
          },
          onResync: () => {
            void this.refresh();
            this.#tell((l) => l.resync?.());
          },
        });
        for await (const event of stream) {
          // The count itself still comes from the poll until the API sends pending events.
          if (isAsksChanged(event)) void this.refreshAsks();
          if (isProxyAsksChanged(event)) void this.refreshProxyAsks();
          this.#tell((l) => l.event?.(event));
        }
      })();
    };
    this.#reopen = open;
    void this.refresh();
    const timer = setInterval(() => void this.refresh(), this.#pollMs);
    open();
    return () => {
      controller.abort();
      clearInterval(timer);
      this.#reopen = null;
    };
  }
}

export const live = new LiveState();
