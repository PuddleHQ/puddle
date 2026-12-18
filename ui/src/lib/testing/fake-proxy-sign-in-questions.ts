// SPDX-License-Identifier: AGPL-3.0-or-later
// A stand-in for the API's proxy sign-in questions (`/api/proxy-sign-in-questions`), answering in
// the shape openapi-fetch returns and keeping answers as the service does. Not shipped (tests
// import it).
import type { components } from "#lib/api/schema.d.ts";
import { copy } from "./copy.ts";

type Answer = components["schemas"]["ProxySignInAnswerView"];

type Init = {
  params?: { path?: Record<string, unknown> };
  body?: { allow?: boolean };
};

export class FakeProxySignInQuestions {
  waiting: string[] = [];
  answers: Answer[] = [];
  calls: string[] = [];
  /** Set to make every call fail the way a stopped service does. */
  down = false;
  /** Status for the next call, then back to success. */
  nextStatus: number | null = null;
  /** The time an answer is stamped with. */
  now = 1_700_000_000_000;

  private reply() {
    const status = this.nextStatus ?? 200;
    this.nextStatus = null;
    const response = { status, ok: status < 400 } as Response;
    return status < 400
      ? {
          data: copy({ waiting: this.waiting, answers: this.answers }),
          response,
        }
      : { error: { error: "refused", message: "refused" }, response };
  }

  private host(init?: Init): string {
    return String(init?.params?.path?.["host"]);
  }

  GET = async (path: string) => {
    this.calls.push(`GET ${path}`);
    if (this.down) throw new TypeError("down");
    return this.reply();
  };

  PUT = async (path: string, init?: Init) => {
    const host = this.host(init);
    this.calls.push(`PUT ${host} ${String(init?.body?.allow)}`);
    if (this.down) throw new TypeError("down");
    if (this.nextStatus === null) {
      this.waiting = this.waiting.filter((h) => h !== host);
      this.answers = [
        ...this.answers.filter((a) => a.host !== host),
        { host, allow: init?.body?.allow === true, at: this.now },
      ].sort((a, b) => a.host.localeCompare(b.host));
    }
    return this.reply();
  };

  DELETE = async (path: string, init?: Init) => {
    const host = this.host(init);
    this.calls.push(`DELETE ${host}`);
    if (this.down) throw new TypeError("down");
    if (this.nextStatus === null) {
      this.answers = this.answers.filter((a) => a.host !== host);
    }
    return this.reply();
  };
}
