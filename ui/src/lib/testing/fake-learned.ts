// SPDX-License-Identifier: AGPL-3.0-or-later
// A stand-in for the workspace interception, learned-hosts, learned-limits and global
// never-decrypt endpoints, in the shape openapi-fetch returns them. It keeps real state, so a
// change shows in the next read. Not shipped (tests import it).
import type { components } from "#lib/api/schema.d.ts";
import { copy } from "./copy.ts";

type Learned = components["schemas"]["LearnedHost"];
type Limits = components["schemas"]["LearnedLimits"];
type View = components["schemas"]["InterceptionView"];
type Init = {
  params?: { path: Record<string, string> };
  body?: Record<string, unknown>;
};

export function learned(host: string, over: Partial<Learned> = {}): Learned {
  return {
    host,
    count: 1,
    first_rejected_at: Date.now() - 2 * 3_600_000,
    last_rejected_at: Date.now() - 60_000,
    passed_through: false,
    expires_in_secs: null,
    ...over,
  };
}

export class FakeLearnedApi {
  hosts: Learned[] = [];
  limits: Limits = { ttl_secs: 43_200, cap: 1024 };
  globalNames: string[] = [];
  view: View = {
    workspace: "w-web" as View["workspace"],
    mode: "inherit",
    effective_mode: "known_only",
    never_decrypt: [],
    global_never_decrypt: [],
  };
  calls: string[] = [];
  bodies: unknown[] = [];
  down = false;
  /** Refuse every write with this message. */
  refuse: string | null = null;

  private reply(status: number, data?: unknown, message = "refused") {
    const response = { status, ok: status < 400 } as Response;
    if (status < 400) return { data: copy(data), response };
    return { error: { error: "invalid", message }, response };
  }

  private write(call: string, init: Init | undefined, apply: () => unknown) {
    this.calls.push(call);
    this.bodies.push(init?.body);
    if (this.down) throw new TypeError("down");
    if (this.refuse !== null) return this.reply(422, undefined, this.refuse);
    return this.reply(200, apply());
  }

  GET = async (path: string) => {
    this.calls.push(`GET ${path}`);
    if (this.down) throw new TypeError("down");
    switch (path) {
      case "/api/workspaces/{id}/interception":
        return this.reply(200, this.view);
      case "/api/workspaces/{id}/interception/learned":
        return this.reply(200, { hosts: this.hosts });
      case "/api/interception/learned-limits":
        return this.reply(200, this.limits);
      case "/api/interception/never-decrypt":
        return this.reply(200, { never_decrypt: this.globalNames });
    }
    return this.reply(404);
  };

  PUT = async (path: string, init?: Init) =>
    this.write(`PUT ${path}`, init, () => {
      const body = init?.body ?? {};
      switch (path) {
        case "/api/workspaces/{id}/interception": {
          if (body["mode"]) {
            this.view.mode = body["mode"] as View["mode"];
            this.view.effective_mode =
              this.view.mode === "inherit"
                ? "known_only"
                : (this.view.mode as View["effective_mode"]);
          }
          if (body["never_decrypt"]) {
            this.view.never_decrypt = body["never_decrypt"] as string[];
          }
          return this.view;
        }
        case "/api/interception/learned-limits":
          this.limits = body as Limits;
          return this.limits;
        case "/api/interception/never-decrypt":
          this.globalNames = body["never_decrypt"] as string[];
          return { never_decrypt: this.globalNames };
      }
      return {};
    });

  DELETE = async (path: string, init?: Init) =>
    this.write(`DELETE ${path}`, init, () => {
      const host = init?.params?.path["host"];
      this.hosts = this.hosts.map((h) =>
        host === undefined || h.host === host
          ? { ...h, passed_through: false, expires_in_secs: null }
          : h,
      );
      return {};
    });

  POST = async (path: string, init?: Init) =>
    this.write(`POST ${path}`, init, () => {
      const host = init?.params?.path["host"];
      this.hosts = this.hosts.filter((h) => h.host !== host);
      return {};
    });
}
