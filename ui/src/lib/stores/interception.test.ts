// SPDX-License-Identifier: AGPL-3.0-or-later
import { beforeEach, describe, expect, it } from "vitest";
import type { components } from "#lib/api/schema.d.ts";
import { INTERCEPTION_NOTICE_KEY } from "#lib/notify/interception.ts";
import { notices } from "#lib/notify/notices.svelte.ts";
import {
  GlobalInterception,
  GlobalNeverDecrypt,
  takeRecommendedMode,
  WorkspaceInterception,
} from "./interception.svelte.ts";
import { stubApi } from "#lib/testing/stub-api.ts";

type View = components["schemas"]["InterceptionView"];

/** The API's interception routes in the shape openapi-fetch returns. */
class Stub {
  view: View = {
    mode: "inherit",
    effective_mode: "known_only",
    global_never_decrypt: ["bank.example"],
    never_decrypt: [],
    workspace: "demo" as View["workspace"],
  };
  global = { never_decrypt: ["bank.example"] };
  calls: string[] = [];
  bodies: unknown[] = [];
  down = false;
  refuse: { status: number; message: string } | null = null;

  private answer<T>(data: T, path: string, body?: unknown) {
    this.calls.push(path);
    if (body !== undefined) this.bodies.push(body);
    if (this.down) throw new TypeError("fetch failed");
    if (this.refuse) {
      const { status, message } = this.refuse;
      return {
        data: undefined,
        error: { message },
        response: { status },
      };
    }
    return { data, error: undefined, response: { status: 200 } };
  }

  async GET(path: string) {
    return path === "/api/interception/never-decrypt"
      ? this.answer(this.global, `GET ${path}`)
      : this.answer(this.view, `GET ${path}`);
  }

  async PUT(
    path: string,
    init: { body: { mode?: View["mode"]; never_decrypt?: string[] } },
  ) {
    if (this.refuse === null) {
      if (path === "/api/interception/never-decrypt") {
        this.global = { never_decrypt: init.body.never_decrypt ?? [] };
      } else {
        this.view = {
          ...this.view,
          mode: init.body.mode ?? this.view.mode,
          effective_mode:
            (init.body.mode ?? this.view.mode) === "inherit"
              ? this.view.effective_mode
              : (init.body.mode as View["effective_mode"]),
          never_decrypt: init.body.never_decrypt ?? this.view.never_decrypt,
        };
      }
    }
    return this.answer(
      path === "/api/interception/never-decrypt" ? this.global : this.view,
      `PUT ${path}`,
      init.body,
    );
  }
}

let api: Stub;
beforeEach(() => {
  api = new Stub();
});

/** A GET whose answers the test releases in the order it chooses. */
function heldGets() {
  const waiting: Array<{
    ok: (r: unknown) => void;
    fail: (e: unknown) => void;
  }> = [];
  const held = {
    GET: () =>
      new Promise((ok, fail) => {
        waiting.push({ ok, fail });
      }),
  };
  return { held, waiting };
}

const answer = (data: unknown) => ({
  data,
  error: undefined,
  response: { status: 200 },
});

describe("WorkspaceInterception", () => {
  it("reads the mode and both lists", async () => {
    const store = new WorkspaceInterception(stubApi(api));
    expect(store.status).toBe("loading");
    await store.load("ws-1");
    expect(store.status).toBe("ready");
    expect(store.mode).toBe("inherit");
    expect(store.effectiveMode).toBe("known_only");
    expect(store.globalNames).toEqual(["bank.example"]);
    expect(api.calls).toEqual(["GET /api/workspaces/{id}/interception"]);
  });

  it("sends only the mode when it is chosen, and shows what the API answers", async () => {
    const store = new WorkspaceInterception(stubApi(api));
    await store.load("ws-1");
    expect(await store.setMode("all")).toEqual({ ok: true });
    expect(api.bodies).toEqual([{ mode: "all" }]);
    expect(store.mode).toBe("all");
    expect(store.effectiveMode).toBe("all");
  });

  it("sends only the names when they are saved", async () => {
    const store = new WorkspaceInterception(stubApi(api));
    await store.load("ws-1");
    await store.saveNames(["a.io"]);
    expect(api.bodies).toEqual([{ never_decrypt: ["a.io"] }]);
    expect(store.names).toEqual(["a.io"]);
  });

  it("keeps the old state and says why when the API refuses a name", async () => {
    const store = new WorkspaceInterception(stubApi(api));
    await store.load("ws-1");
    api.refuse = { status: 422, message: "10.0.0.1 is an IP address" };
    const result = await store.saveNames(["10.0.0.1"]);
    expect(result).toEqual({
      ok: false,
      message: "10.0.0.1 is an IP address.",
    });
    expect(store.names).toEqual([]);
  });

  it("fails to load without a service and with a refusal", async () => {
    const store = new WorkspaceInterception(stubApi(api));
    api.down = true;
    await store.load("ws-1");
    expect(store.status).toBe("failed");
    expect(store.reason).toBe("Puddle's service isn't answering.");
    api.down = false;
    api.refuse = { status: 404, message: "no such workspace" };
    await store.load("ws-1");
    expect(store.reason).toBe("No such workspace.");
    expect(await store.setMode("all")).toEqual({
      ok: false,
      message: "No such workspace.",
    });
  });

  it("reads again quietly: what is shown stays while it reads and when it fails", async () => {
    const store = new WorkspaceInterception(stubApi(api));
    await store.load("ws-1");
    api.view = { ...api.view, never_decrypt: ["pinned.example"] };
    const reading = store.load("ws-1", true);
    expect(store.status).toBe("ready");
    await reading;
    expect(store.names).toEqual(["pinned.example"]);
    api.refuse = { status: 500, message: "store broken" };
    await store.load("ws-1", true);
    expect(store.status).toBe("ready");
    expect(store.reason).toBeNull();
    api.refuse = null;
    api.down = true;
    await store.load("ws-1", true);
    expect(store.status).toBe("ready");
    expect(store.names).toEqual(["pinned.example"]);
  });

  it("a save when the service is down reports it", async () => {
    const store = new WorkspaceInterception(stubApi(api));
    await store.load("ws-1");
    api.down = true;
    expect(await store.setMode("all")).toEqual({
      ok: false,
      message: "Puddle's service isn't answering.",
    });
  });

  it("shows an accepted save although a later save was refused", async () => {
    const view = new Stub().view;
    const puts: Array<(r: unknown) => void> = [];
    const held = {
      GET: async () => answer(view),
      PUT: () => new Promise((ok) => puts.push(ok)),
    };
    const store = new WorkspaceInterception(stubApi(held));
    await store.load("ws-1");
    const first = store.setMode("all");
    const second = store.saveNames(["bad"]);
    puts[1]!({
      data: undefined,
      error: { message: "bad is not a host" },
      response: { status: 422 },
    });
    expect((await second).ok).toBe(false);
    puts[0]!(answer({ ...view, mode: "all", effective_mode: "all" }));
    expect(await first).toEqual({ ok: true });
    expect(store.mode).toBe("all");
  });

  it("ignores a slow load that a newer one has overtaken", async () => {
    const { held, waiting } = heldGets();
    const store = new WorkspaceInterception(stubApi(held));
    const stale = store.load("ws-1");
    const fresh = store.load("ws-2");
    waiting[1]!.ok(answer({ ...new Stub().view, never_decrypt: ["new.io"] }));
    await fresh;
    waiting[0]!.ok(answer({ ...new Stub().view, never_decrypt: ["old.io"] }));
    await stale;
    expect(store.names).toEqual(["new.io"]);
    expect(store.status).toBe("ready");
  });

  it("ignores a slow load that fails after a newer one has answered", async () => {
    const { held, waiting } = heldGets();
    const store = new WorkspaceInterception(stubApi(held));
    const stale = store.load("ws-1");
    const fresh = store.load("ws-2");
    waiting[1]!.ok(answer({ ...new Stub().view, never_decrypt: ["new.io"] }));
    await fresh;
    waiting[0]!.fail(new TypeError("fetch failed"));
    await stale;
    expect(store.names).toEqual(["new.io"]);
    expect(store.status).toBe("ready");
    expect(store.reason).toBeNull();
  });
});

describe("GlobalNeverDecrypt", () => {
  it("reads and replaces the list", async () => {
    const store = new GlobalNeverDecrypt(stubApi(api));
    await store.load();
    expect(store.status).toBe("ready");
    expect(store.names).toEqual(["bank.example"]);
    expect(await store.save(["x.io", "y.io"])).toEqual({ ok: true });
    expect(api.bodies).toEqual([{ never_decrypt: ["x.io", "y.io"] }]);
    expect(store.names).toEqual(["x.io", "y.io"]);
  });

  it("fails to load and to save", async () => {
    const store = new GlobalNeverDecrypt(stubApi(api));
    api.down = true;
    await store.load();
    expect(store.status).toBe("failed");
    api.down = false;
    await store.load();
    api.refuse = { status: 422, message: "too many names" };
    expect(await store.save(["x.io"])).toEqual({
      ok: false,
      message: "Too many names.",
    });
    expect(store.names).toEqual(["bank.example"]);
    api.refuse = null;
    api.down = true;
    expect((await store.save(["x.io"])).ok).toBe(false);
  });

  it("ignores a slow load that a newer one has overtaken", async () => {
    const { held, waiting } = heldGets();
    const store = new GlobalNeverDecrypt(stubApi(held));
    const stale = store.load();
    const fresh = store.load();
    waiting[1]!.ok(answer({ never_decrypt: ["new.io"] }));
    await fresh;
    waiting[0]!.ok(answer({ never_decrypt: ["old.io"] }));
    await stale;
    expect(store.names).toEqual(["new.io"]);
    expect(store.status).toBe("ready");
  });

  it("ignores a slow load that fails after a newer one has answered", async () => {
    const { held, waiting } = heldGets();
    const store = new GlobalNeverDecrypt(stubApi(held));
    const stale = store.load();
    const fresh = store.load();
    waiting[1]!.ok(answer({ never_decrypt: ["new.io"] }));
    await fresh;
    waiting[0]!.fail(new TypeError("fetch failed"));
    await stale;
    expect(store.names).toEqual(["new.io"]);
    expect(store.status).toBe("ready");
    expect(store.reason).toBeNull();
  });
});

describe("GlobalInterception saves", () => {
  it("keeps the later save when the earlier one is answered last", async () => {
    const view = (mode: string, learn: boolean) => ({
      data: {
        mode,
        chosen: true,
        learn_from_rejections: learn,
        curated: [],
        notice_seen: true,
      },
      response: { ok: true, status: 200 },
    });
    const releases: ((v: unknown) => void)[] = [];
    const g = new GlobalInterception(
      stubApi({
        GET: async () => view("known_only", true),
        PUT: () => new Promise((r) => releases.push(r)),
      }),
    );
    const first = g.setMode("all");
    const second = g.setLearning(false);
    releases[1]!(view("all", false));
    await second;
    releases[0]!(view("all", true));
    await first;
    expect(g.learn).toBe(false);
  });
});

const settings = (over: Record<string, unknown> = {}) => ({
  mode: "known_only",
  chosen: false,
  learn_from_rejections: true,
  curated: ["a.example"],
  notice_seen: false,
  ...over,
});
const ok = (data: unknown) => ({ data, response: { status: 200 } });

describe("GlobalInterception reads", () => {
  it("shows what the API answers", async () => {
    const g = new GlobalInterception(
      stubApi({
        GET: async () =>
          ok(
            settings({
              mode: "all",
              chosen: true,
              learn_from_rejections: false,
            }),
          ),
      }),
    );
    expect(g.status).toBe("loading");
    await g.load();
    expect(g.status).toBe("ready");
    expect(g.mode).toBe("all");
    expect(g.chosen).toBe(true);
    expect(g.learn).toBe(false);
    expect(g.curated).toEqual(["a.example"]);
    expect(g.reason).toBeNull();
  });

  it("fails with the API's words when the read is refused, and says the service is down when it throws", async () => {
    const refused = new GlobalInterception(
      stubApi({
        GET: async () => ({
          error: { message: "only the owner may do that" },
          response: { status: 403 },
        }),
      }),
    );
    await refused.load();
    expect(refused.status).toBe("failed");
    expect(refused.reason).toBe("Only the owner may do that.");

    const down = new GlobalInterception(
      stubApi({
        GET: async () => {
          throw new TypeError("fetch failed");
        },
      }),
    );
    await down.load();
    expect(down.status).toBe("failed");
    expect(down.reason).toBe("Puddle's service isn't answering.");
  });

  it("does not show the answer of a refused save", async () => {
    const g = new GlobalInterception(
      stubApi({
        GET: async () => ok(settings()),
        PUT: async () => ({
          error: { message: "no" },
          response: { status: 400 },
        }),
      }),
    );
    await g.load();
    expect(await g.setMode("all")).toEqual({ ok: false, message: "No." });
    expect(g.mode).toBe("known_only");
  });

  it("says the service is down when a save does not arrive", async () => {
    const g = new GlobalInterception(
      stubApi({
        GET: async () => ok(settings()),
        PUT: async () => {
          throw new TypeError("fetch failed");
        },
      }),
    );
    expect(await g.setLearning(false)).toEqual({
      ok: false,
      message: "Puddle's service isn't answering.",
    });
  });

  it("settles the one-time notice when a save answers chosen, and leaves it when neither flag is set", async () => {
    notices.add({ key: INTERCEPTION_NOTICE_KEY, tone: "info", title: "New" });
    let answer = settings();
    const g = new GlobalInterception(
      stubApi({
        GET: async () => ok(settings()),
        PUT: async () => ok(answer),
      }),
    );
    await g.setLearning(false);
    expect(notices.items.map((n) => n.key)).toEqual([INTERCEPTION_NOTICE_KEY]);
    answer = settings({ chosen: true });
    await g.setMode("all");
    expect(notices.items).toEqual([]);
  });
});

describe("takeRecommendedMode", () => {
  const stub = (answer: unknown) => {
    const puts: unknown[] = [];
    return {
      puts,
      api: {
        GET: async () => answer,
        PUT: async (_p: string, init: { body: unknown }) => {
          puts.push(init.body);
          return ok(settings({ chosen: true }));
        },
      } as never,
    };
  };

  it("saves the recommended mode on an install that has not chosen", async () => {
    const { puts, api } = stub(ok(settings()));
    await takeRecommendedMode(api);
    expect(puts).toEqual([{ mode: "all_except_curated" }]);
  });

  it("leaves a chosen install alone", async () => {
    const { puts, api } = stub(ok(settings({ chosen: true, mode: "all" })));
    await takeRecommendedMode(api);
    expect(puts).toEqual([]);
  });

  it("saves nothing when the read failed", async () => {
    const { puts, api } = stub({ error: {}, response: { status: 500 } });
    await takeRecommendedMode(api);
    expect(puts).toEqual([]);
  });
});
