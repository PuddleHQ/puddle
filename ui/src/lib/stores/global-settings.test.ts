// SPDX-License-Identifier: AGPL-3.0-or-later
import { beforeEach, describe, expect, it } from "vitest";
import { MS_TERMS_VERSION } from "#lib/settings/model.ts";
import { FakeSettings } from "#lib/testing/fake-settings.ts";
import { GlobalSettings } from "./global-settings.svelte.ts";
import { expectQuietReload } from "#lib/testing/quiet-reload.ts";
import { stubApi } from "#lib/testing/stub-api.ts";

let api: FakeSettings;
let store: GlobalSettings;

beforeEach(() => {
  api = new FakeSettings();
  store = new GlobalSettings(stubApi(api));
});

describe("loading", () => {
  it("reads settings and consents", async () => {
    expect(store.status).toBe("loading");
    await store.load();
    expect(store.status).toBe("ready");
    expect(store.view?.effective.memory.value).toBe(8192);
    expect(store.consents?.vscode_server.state).toBe("not_asked");
  });

  it("fails without a service or on a refusal, and says when a newer Puddle wrote them", async () => {
    api.down = true;
    await store.load();
    expect(store.status).toBe("failed");
    api.down = false;
    api.refuse.set("GET /api/settings", {
      status: 500,
      error: "internal",
      message: "x",
    });
    await store.load();
    expect(store.status).toBe("failed");
    api.refuse.set("GET /api/settings", {
      status: 409,
      error: "newer_settings",
      message: "newer",
    });
    await store.load();
    expect(store.status).toBe("newer");
  });

  it("keeps the reason a damaged settings file is refused with, from either read", async () => {
    const reason = "Puddle cannot read the global settings: not an object";
    api.refuse.set("GET /api/settings", {
      status: 409,
      error: "settings_unreadable",
      message: reason,
    });
    await store.load();
    expect(store.status).toBe("failed");
    expect(store.reason).toBe(reason);
    api.refuse.clear();
    api.refuse.set("GET /api/consents", {
      status: 409,
      error: "settings_unreadable",
      message: reason,
    });
    await store.load();
    expect(store.reason).toBe(reason);
    // An ordinary failure shows its own reason, and a good read clears the old one.
    api.refuse.clear();
    api.down = true;
    await store.load();
    expect(store.reason).toBe("Puddle's service isn't answering.");
    api.down = false;
    await store.load();
    expect(store.status).toBe("ready");
    expect(store.reason).toBeNull();
  });

  it("a quiet load keeps what it has when it fails", async () => {
    await store.load();
    api.down = true;
    await store.load(true);
    expect(store.status).toBe("ready");
    api.down = false;
    api.refuse.set("GET /api/consents", {
      status: 500,
      error: "internal",
      message: "x",
    });
    await store.load(true);
    expect(store.status).toBe("ready");
    expect(store.view).not.toBeNull();
  });
});

describe("saving", () => {
  it("needs the settings loaded first", async () => {
    expect(await store.save({ ui: { sound: true } })).toEqual({
      ok: false,
      message: "Settings aren't loaded.",
    });
  });

  it("sends the whole document with the change and keeps the answer", async () => {
    await store.load();
    expect(await store.save({ layer: { memory: 4096 } })).toEqual({ ok: true });
    expect(store.view?.effective.memory).toEqual({
      value: 4096,
      source: "global",
    });
    expect(await store.save({ ui: { theme: "dark" } })).toEqual({ ok: true });
    // The second save still carries the first change.
    expect(store.view?.workspace_defaults.memory).toBe(4096);
    expect(store.view?.ui.theme).toBe("dark");
  });

  it("runs saves one after another, each from the answer before", async () => {
    await store.load();
    const results = await Promise.all([
      store.save({ ui: { sound: true } }),
      store.save({ ui: { notifications: false } }),
    ]);
    expect(results).toEqual([{ ok: true }, { ok: true }]);
    expect(store.view?.ui.sound).toBe(true);
    expect(store.view?.ui.notifications).toBe(false);
  });

  it("still runs the saves queued behind one that threw", async () => {
    await store.load();
    const broken = new Proxy(
      {},
      {
        ownKeys: () => {
          throw new Error("unreadable patch");
        },
      },
    );
    const results = await Promise.allSettled([
      store.save({ ui: broken }),
      store.save({ ui: { sound: true } }),
    ]);
    expect(results[0]?.status).toBe("rejected");
    expect(results[1]).toEqual({ status: "fulfilled", value: { ok: true } });
    expect(store.view?.ui.sound).toBe(true);
  });

  it("reports a refusal, a newer Puddle and a missing service", async () => {
    await store.load();
    api.refuse.set("PUT /api/settings", {
      status: 422,
      error: "invalid",
      message: "too small",
    });
    expect(await store.save({ layer: { memory: 1 } })).toEqual({
      ok: false,
      message: "Too small.",
    });
    api.refuse.set("PUT /api/settings", {
      status: 422,
      error: "invalid",
      message: "",
    });
    expect((await store.save({})).ok).toBe(false);
    api.refuse.set("PUT /api/settings", {
      status: 409,
      error: "newer_settings",
      message: "x",
    });
    const newer = await store.save({});
    expect(!newer.ok && newer.message).toMatch(/newer Puddle/);
    api.down = true;
    expect(await store.save({})).toEqual({
      ok: false,
      message: "Puddle's service isn't answering.",
    });
  });
});

describe("a read that began before a save", () => {
  it("does not put the older settings back over the saved ones", async () => {
    await store.load();
    // A second read starts, and its answer is held until the save below has landed.
    const stale = structuredClone(await api.GET("/api/settings"));
    let release: () => void = () => undefined;
    const held = new Promise<void>((resolve) => (release = resolve));
    const real = api.GET;
    let first = true;
    api.GET = (async (path: string) => {
      const answer = await real(path);
      if (first && path === "/api/settings") {
        first = false;
        await held;
        return stale;
      }
      return answer;
    }) as never;
    const reading = store.load();
    expect(await store.save({ ui: { density: "compact" } })).toEqual({
      ok: true,
    });
    release();
    await reading;
    expect(store.view?.ui.density).toBe("compact");
    expect(store.status).toBe("ready");
  });
});

describe("a save from a stale read", () => {
  it("sends the revision it read, and goes through while nothing changed", async () => {
    await store.load();
    expect((await store.save({ ui: { sound: true } })).ok).toBe(true);
    expect(api.bodies.at(-1)).toMatchObject({
      revision: expect.stringContaining("null"),
    });
    expect(store.view?.revision).toBe(api.revision());
    expect((await store.save({ ui: { badge: false } })).ok).toBe(true);
    expect(api.ui).toMatchObject({ sound: true, badge: false });
  });

  it("is refused when another client changed a setting, shows theirs, and applies the edit on the next save", async () => {
    await store.load();
    api.ui = { ...api.ui, sound: true };
    const refused = await store.save({ ui: { badge: false } });
    expect(!refused.ok && refused.message).toMatch(/changed somewhere else/);
    expect(api.ui.badge).toBeNull();
    expect(store.status).toBe("ready");
    expect(store.view?.ui.sound).toBe(true);
    expect((await store.save({ ui: { badge: false } })).ok).toBe(true);
    expect(api.ui).toMatchObject({ sound: true, badge: false });
  });
});

describe("Microsoft's server", () => {
  it("records the consent with the terms version, then chooses the server", async () => {
    await store.load();
    expect(await store.grantMicrosoft(true)).toEqual({ ok: true });
    expect(api.consent).toMatchObject({
      state: "granted",
      terms_version: MS_TERMS_VERSION,
    });
    expect(store.consents?.vscode_server.state).toBe("granted");
    expect(store.view?.vscode_server).toMatchObject({
      server: "microsoft",
      telemetry: true,
    });
  });

  it("leaves telemetry off when the box was not checked", async () => {
    await store.load();
    await store.grantMicrosoft(false);
    expect(store.view?.vscode_server.telemetry).toBe(false);
  });

  it("stops at a refused or unreachable consent and chooses nothing", async () => {
    await store.load();
    api.refuse.set("PUT /api/consents/{kind}", {
      status: 422,
      error: "invalid",
      message: "no",
    });
    expect(await store.grantMicrosoft(false)).toEqual({
      ok: false,
      message: "No.",
    });
    api.refuse.set("PUT /api/consents/{kind}", {
      status: 422,
      error: "invalid",
      message: "no",
    });
    expect(await store.withdrawMicrosoft()).toEqual({
      ok: false,
      message: "No.",
    });
    api.down = true;
    expect((await store.grantMicrosoft(false)).ok).toBe(false);
    api.down = false;
    expect(store.view?.vscode_server.server).toBeNull();
    expect(api.consent.state).toBe("not_asked");
  });
});

describe("withdrawing Microsoft's terms", () => {
  it("says so when the settings can't be read again, as the page would show the old server", async () => {
    await store.load();
    await store.grantMicrosoft(false);
    api.refuse.set("GET /api/settings", {
      status: 500,
      error: "failed",
      message: "boom",
    });
    const result = await store.withdrawMicrosoft();
    expect(result.ok).toBe(false);
    expect(store.view?.vscode_server.server).toBe("microsoft");
    expect(store.consents?.vscode_server.state).toBe("declined");
  });
});

describe("a read after a save", () => {
  it.each([
    ["withdrawing Microsoft's terms", () => store.withdrawMicrosoft()],
    [
      "a save that another client's change refused",
      () => {
        api.ui = { ...api.ui, sound: true };
        return store.save({ ui: { badge: false } });
      },
    ],
  ])(
    "keeps the page as it is while it reads again after %s",
    async (_name, trigger) => {
      await store.load();
      await expectQuietReload({
        api,
        status: () => store.status,
        shown: () => store.view,
        trigger,
      });
    },
  );
});
