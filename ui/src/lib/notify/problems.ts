// SPDX-License-Identifier: AGPL-3.0-or-later
// Background problems: something Puddle did on its own failed (a sweep, a clean-up, a start-up
// step), so no request carried the error. The host lists them (`GET /api/problems`) and says when
// the list changed (`problems_changed`); each becomes one notice that goes away with its cause.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import type { components } from "#lib/api/schema.d.ts";
import { problemLink } from "#lib/workspaces/problem-links.ts";
import type { Notifier } from "./notifier.ts";

type Problem = components["schemas"]["Problem"];

const noticeKey = (key: string) => `problem:${key}`;

export class ProblemNotices {
  readonly #notifier: Notifier;
  readonly #api: Pick<ApiClient, "GET">;
  /**
   * What each listed problem said when its notice was raised. A problem that has not changed is not
   * raised again, so a notice the user dismissed stays dismissed; one that left the list can be
   * withdrawn, and one that comes back or says something new is raised afresh.
   */
  #raised = new Map<string, string>();
  /** Counts reads as they start; only the latest read's answer is applied. */
  #reads = 0;

  constructor(notifier: Notifier, api: Pick<ApiClient, "GET"> = defaultApi) {
    this.#notifier = notifier;
    this.#api = api;
  }

  /** Rereads the list on the event that says it changed; false for any other event. */
  handle(raw: unknown): boolean {
    if (
      typeof raw !== "object" ||
      raw === null ||
      (raw as { type?: unknown }).type !== "problems_changed"
    ) {
      return false;
    }
    void this.refresh();
    return true;
  }

  /** Makes the notices match the host's list; never throws. A failed read leaves them as they are. */
  async refresh(): Promise<void> {
    const read = ++this.#reads;
    let problems: Problem[];
    try {
      const { data } = await this.#api.GET("/api/problems");
      if (!data || !Array.isArray(data.problems)) return;
      problems = data.problems;
    } catch {
      return;
    }
    // A newer read started while this one waited: its answer is the later truth.
    if (read !== this.#reads) return;
    const now = new Map<string, string>();
    for (const problem of problems) {
      const said = JSON.stringify([
        problem.title,
        problem.detail,
        problem.workspace,
      ]);
      now.set(problem.key, said);
      if (this.#raised.get(problem.key) === said) continue;
      const found = problemLink(problem);
      const link = found ? { link: found } : {};
      this.#notifier.notify({
        key: noticeKey(problem.key),
        tone: "warning",
        title: problem.title,
        detail: problem.detail,
        ...link,
      });
    }
    for (const key of this.#raised.keys()) {
      if (!now.has(key)) this.#notifier.resolve(noticeKey(key));
    }
    this.#raised = now;
  }
}
