// SPDX-License-Identifier: AGPL-3.0-or-later
import { beforeEach, describe, expect, it } from "vitest";
import { FakeWorkspaces } from "#lib/testing/fake-workspaces.ts";
import { WorkspaceSettings } from "./workspace-settings.svelte.ts";
import { stubApi } from "#lib/testing/stub-api.ts";

let api: FakeWorkspaces;
let settings: WorkspaceSettings;

beforeEach(() => {
  api = new FakeWorkspaces();
  settings = new WorkspaceSettings(stubApi(api));
});

describe("loading", () => {
  it("reads the overrides, what is in effect and the global values", async () => {
    expect(settings.status).toBe("loading");
    await settings.load("demo");
    expect(settings.status).toBe("ready");
    expect(settings.overrides?.memory).toBeNull();
    expect(settings.effective?.memory).toEqual({
      value: 8192,
      source: "global",
    });
    expect(settings.global?.memory.value).toBe(8192);
  });

  it("reads the port switches, the CPU maximum and the fields it does not know", async () => {
    expect(settings.maxCpus).toBe(1);
    api.ports["demo"] = { auto_forward: false };
    api.hostCpus = 6;
    api.unknown["demo"] = ["future_field"];
    await settings.load("demo");
    expect(settings.ports).toEqual({ auto_forward: false });
    expect(settings.maxCpus).toBe(6);
    expect(settings.unknownFields).toEqual(["future_field"]);
  });

  it("fails without a service, and on a refusal", async () => {
    api.down = true;
    await settings.load("demo");
    expect(settings.status).toBe("failed");
    api.down = false;
    api.refuse.set("GET /api/settings", { status: 500, message: "x" });
    await settings.load("demo");
    expect(settings.status).toBe("failed");
  });

  it("keeps the reason a damaged settings file is refused with, and clears it on a good read", async () => {
    const reason = "Puddle cannot read the settings of workspace demo: x";
    api.refuse.set("GET /api/settings/workspaces/{workspace}", {
      status: 409,
      error: "settings_unreadable",
      message: reason,
    });
    await settings.load("demo");
    expect(settings.status).toBe("failed");
    expect(settings.reason).toBe(reason);
    api.refuse.set("GET /api/settings", { status: 500, message: "x" });
    await settings.load("demo");
    expect(settings.reason).toBe("X.");
    await settings.load("demo");
    expect(settings.status).toBe("ready");
    expect(settings.reason).toBeNull();
  });

  it("a quiet reload keeps the form on screen even when it fails", async () => {
    await settings.load("demo");
    api.down = true;
    await settings.load("demo", true);
    expect(settings.status).toBe("ready");
    api.down = false;
    api.refuse.set("GET /api/settings", { status: 500, message: "x" });
    await settings.load("demo", true);
    expect(settings.status).toBe("ready");
  });

  it("ignores an answer that a newer load has overtaken", async () => {
    await settings.load("seed");
    api.overrides["old"] = { ...settings.overrides!, memory: 1024 };
    const real = api.GET;
    let slow = true;
    api.GET = async (
      path: string,
      init?: { params?: { path?: Record<string, unknown> } },
    ) => {
      const result = await real(path, init);
      if (slow && path === "/api/settings/workspaces/{workspace}") {
        slow = false;
        await new Promise((r) => setTimeout(r, 20));
      }
      return result;
    };
    const first = settings.load("old");
    await settings.load("new");
    await first;
    expect(settings.overrides?.memory).toBeNull();
  });
});

describe("saving", () => {
  it("sends the whole layer with the change and keeps what the service answers", async () => {
    await settings.load("demo");
    expect(await settings.change({ memory: 4096 })).toEqual({ ok: true });
    expect(api.bodies.at(-1)).toMatchObject({
      overrides: { memory: 4096, clipboard_read: null, zoom_hotkeys: null },
    });
    expect(settings.overrides?.memory).toBe(4096);
    expect(settings.effective?.memory).toEqual({
      value: 4096,
      source: "workspace",
    });
    await settings.change({ memory: null });
    expect(settings.effective?.memory.source).toBe("global");
  });

  it("keeps both of two quick changes, the second sent on top of the first's answer", async () => {
    await settings.load("demo");
    const real = api.PUT;
    let release: () => void = () => {};
    const gate = new Promise<void>((done) => (release = done));
    let first = true;
    api.PUT = async (...args: Parameters<typeof real>) => {
      const answer = await real(...args);
      if (first) {
        first = false;
        await gate;
      }
      return answer;
    };
    const one = settings.change({ memory: 4096 });
    const two = settings.change({ zoom_hotkeys: false });
    release();
    await Promise.all([one, two]);
    expect(api.overrides["demo"]).toMatchObject({
      memory: 4096,
      zoom_hotkeys: false,
    });
    expect(settings.overrides).toMatchObject({
      memory: 4096,
      zoom_hotkeys: false,
    });
  });

  it("keeps what it had when the service refuses, and says why", async () => {
    await settings.load("demo");
    api.refuse.set("PUT /api/settings/workspaces/{workspace}", {
      status: 422,
      message: "Memory is too small.",
    });
    expect(await settings.change({ memory: 1 })).toEqual({
      ok: false,
      message: "Memory is too small.",
    });
    expect(settings.overrides?.memory).toBeNull();
  });

  it("sends the revision it read, and the one a save answered with on the next save", async () => {
    await settings.load("demo");
    const read = api.settingsRevision("demo");
    await settings.change({ memory: 4096 });
    expect(api.bodies.at(-1)).toMatchObject({ revision: read });
    const saved = api.settingsRevision("demo");
    expect(saved).not.toBe(read);
    await settings.change({ zoom_hotkeys: false });
    expect(api.bodies.at(-1)).toMatchObject({ revision: saved });
    expect(settings.overrides).toMatchObject({
      memory: 4096,
      zoom_hotkeys: false,
    });
  });

  it("refuses a save over settings changed elsewhere, shows the current ones and saves again on top", async () => {
    await settings.load("demo");
    api.overrides["demo"] = { ...settings.overrides!, memory: 2048 };
    const result = await settings.change({ zoom_hotkeys: false });
    expect(result).toEqual({
      ok: false,
      message: expect.stringContaining("changed somewhere else"),
    });
    expect(api.overrides["demo"]?.zoom_hotkeys).toBeNull();
    expect(settings.status).toBe("ready");
    expect(settings.overrides?.memory).toBe(2048);
    expect(await settings.change({ zoom_hotkeys: false })).toEqual({
      ok: true,
    });
    expect(api.overrides["demo"]).toMatchObject({
      memory: 2048,
      zoom_hotkeys: false,
    });
  });

  it("says the service is down", async () => {
    await settings.load("demo");
    api.down = true;
    expect(await settings.change({ memory: 4096 })).toEqual({
      ok: false,
      message: "Puddle's service isn't answering.",
    });
  });

  it("can't save before it has loaded", async () => {
    expect(await settings.change({ memory: 4096 })).toEqual({
      ok: false,
      message: "Settings aren't loaded.",
    });
  });
});

describe("the tool switches", () => {
  it("reads the workspace's switches and the global one", async () => {
    api.tools["demo"] = { mise: false, repo_code: null };
    api.globalMise = false;
    await settings.load("demo");
    expect(settings.tools).toEqual({ mise: false, repo_code: null });
    expect(settings.globalMise).toBe(false);
  });

  it("treats the layer as off in a build without it, whatever the switch stores", async () => {
    api.globalMise = true;
    api.miseAvailable = false;
    await settings.load("demo");
    expect(settings.globalMise).toBe(false);
  });

  it("treats an unset global switch as on", async () => {
    await settings.load("demo");
    expect(settings.globalMise).toBe(true);
  });

  it("saves a switch with the stored overrides and tools, and an override save keeps the switches", async () => {
    await settings.load("demo");
    expect(await settings.changeTools({ repo_code: false })).toEqual({
      ok: true,
    });
    expect(api.tools["demo"]).toEqual({ mise: null, repo_code: false });
    // A later override change must not reset the switches (the API replaces the document).
    await settings.change({ zoom_hotkeys: false });
    expect(api.tools["demo"]).toEqual({ mise: null, repo_code: false });
    expect(settings.tools.repo_code).toBe(false);
  });

  it("reports a refused save", async () => {
    await settings.load("demo");
    api.refuse.set("PUT /api/settings/workspaces/{workspace}", {
      status: 500,
      message: "no",
    });
    expect((await settings.changeTools({ mise: false })).ok).toBe(false);
  });
});

describe("the port switches", () => {
  it("saves the automatic forward switch and keeps the tools through a later save", async () => {
    await settings.load("demo");
    expect(await settings.changePorts({ auto_forward: false })).toEqual({
      ok: true,
    });
    expect(api.ports["demo"]).toEqual({ auto_forward: false });
    expect(settings.ports.auto_forward).toBe(false);
    await settings.changeTools({ mise: false });
    expect(api.ports["demo"]).toEqual({ auto_forward: false });
  });
});

describe("a refusal's words", () => {
  it("read as a sentence", async () => {
    await settings.load("demo");
    api.refuse.set("PUT /api/settings/workspaces/{workspace}", {
      status: 500,
      message: "no save",
    });
    expect(await settings.changeTools({ mise: false })).toEqual({
      ok: false,
      message: "No save.",
    });
  });
});
