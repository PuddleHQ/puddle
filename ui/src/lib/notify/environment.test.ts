// SPDX-License-Identifier: AGPL-3.0-or-later
import { beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentNotices } from "./environment.ts";
import { InAppNotifier } from "./notifier.ts";
import { NoticeCenter } from "./notices.svelte.ts";
import { NoticeWatcher } from "./watcher.ts";
import { globalSettings } from "#lib/stores/global-settings.svelte.ts";

let center: NoticeCenter;
let notices: EnvironmentNotices;
let portNotice = true;

const envFailed = {
  type: "workspace_env_failed",
  workspace: "web",
  reason: "the credential store is locked",
};
const portFailed = {
  type: "workspace_port_forward_failed",
  workspace: "web",
  guest_port: 3000,
  host_port: 3001,
  reason: "port 3001 on this computer is in use by node; choose another port",
};

beforeEach(() => {
  center = new NoticeCenter();
  portNotice = true;
  ports = { running: true, ports: [] };
  notices = new EnvironmentNotices(
    new InAppNotifier(center),
    () => portNotice,
    {
      GET: vi.fn(() => Promise.resolve({ data: ports })),
    } as never,
  );
});

type Row = { guest_port: number; listening: boolean; forwarded: boolean };
let ports: { running: boolean; ports: Row[] };
const portsChanged = { type: "workspace_ports_changed", workspace: "web" };
const keys = () => center.items.map((n) => n.key);
/** Lets the read the event started finish. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("a change that did not reach a running workspace", () => {
  it("says why and links to the environment tab", () => {
    expect(notices.handle(envFailed)).toBe(true);
    expect(center.items).toHaveLength(1);
    expect(center.items[0]).toMatchObject({
      key: "env:web",
      tone: "warning",
      title: "A change to the environment of web did not reach it.",
      detail: "the credential store is locked",
      link: { href: "/workspaces/web/settings/environment" },
    });
  });

  it("replaces the notice for the same workspace instead of piling up", () => {
    notices.handle(envFailed);
    notices.handle({ ...envFailed, reason: "again" });
    expect(center.items).toHaveLength(1);
    expect(center.items[0]?.detail).toBe("again");
  });
});

describe("a kept forward that could not be opened", () => {
  it("names both ports, says why and links to the ports tab", () => {
    expect(notices.handle(portFailed)).toBe(true);
    expect(center.items[0]).toMatchObject({
      key: "port:web:3000",
      tone: "warning",
      title: "Port 3000 of web could not be forwarded to 127.0.0.1:3001.",
      link: { href: "/workspaces/web/settings/ports" },
    });
    expect(center.items[0]?.detail).toContain("in use by node");
  });
});

describe("kept forwards that could not be read", () => {
  it("says no forward was opened and names no port", () => {
    expect(
      notices.handle({
        type: "workspace_port_pins_unreadable",
        workspace: "web",
        reason: "the database is locked",
      }),
    ).toBe(true);
    expect(center.items[0]).toMatchObject({
      key: "port-pins:web",
      tone: "warning",
      title:
        "The kept port forwards of web could not be read, so none was opened.",
      link: { href: "/workspaces/web/settings/ports" },
    });
    expect(center.items[0]?.title).not.toContain("127.0.0.1:0");
  });
});

describe("a port that began to listen", () => {
  const listening = {
    type: "workspace_port_listening",
    workspace: "web",
    guest_port: 3000,
    host_port: 3000,
  };

  it("says where a forwarded port opened and links to the ports tab", () => {
    expect(notices.handle(listening)).toBe(true);
    expect(center.items[0]).toMatchObject({
      key: "listening:web:3000",
      title: "Port 3000 of web is open on this computer at 127.0.0.1:3000.",
      link: { href: "/workspaces/web/settings/ports", label: "Open the ports" },
    });
  });

  it("offers the forward when Puddle did not open one", () => {
    expect(notices.handle({ ...listening, host_port: null })).toBe(true);
    expect(center.items[0]).toMatchObject({
      title: "Port 3000 of web started listening.",
      link: { label: "Forward it" },
    });
  });

  it("raises nothing, but still handles the event, with the switch off", () => {
    portNotice = false;
    expect(notices.handle(listening)).toBe(true);
    expect(notices.handle({ ...listening, host_port: null })).toBe(true);
    expect(center.items).toEqual([]);
  });

  it("does not silence the failure notices with the switch off", () => {
    portNotice = false;
    expect(notices.handle(portFailed)).toBe(true);
    expect(center.items).toHaveLength(1);
  });

  it("ignores an event with a missing field", () => {
    expect(notices.handle({ ...listening, guest_port: "x" })).toBe(false);
  });
});

describe("a port notice after the port changed", () => {
  const listening = {
    type: "workspace_port_listening",
    workspace: "web",
    guest_port: 3000,
    host_port: 3000,
  };
  const row = (over: Partial<Row> = {}): Row => ({
    guest_port: 3000,
    listening: true,
    forwarded: true,
    ...over,
  });

  it("stays while the port listens and its forward is open", async () => {
    notices.handle(listening);
    ports.ports = [row()];
    notices.handle(portsChanged);
    await settle();
    expect(keys()).toEqual(["listening:web:3000"]);
  });

  it("ends when the port stops listening", async () => {
    notices.handle(listening);
    ports.ports = [];
    notices.handle(portsChanged);
    await settle();
    expect(keys()).toEqual([]);
  });

  it("ends when the forward closed while the port still listens", async () => {
    notices.handle(listening);
    ports.ports = [row({ forwarded: false })];
    notices.handle(portsChanged);
    await settle();
    expect(keys()).toEqual([]);
  });

  it("stays for a port that was never forwarded while it listens", async () => {
    notices.handle({ ...listening, host_port: null });
    ports.ports = [row({ forwarded: false })];
    notices.handle(portsChanged);
    await settle();
    expect(keys()).toEqual(["listening:web:3000"]);
  });

  it("ends when the workspace is no longer running", async () => {
    notices.handle(listening);
    ports = { running: false, ports: [row()] };
    notices.handle(portsChanged);
    await settle();
    expect(keys()).toEqual([]);
  });

  it("ends only the port that changed, and only in its workspace", async () => {
    notices.handle(listening);
    notices.handle({ ...listening, guest_port: 4000, host_port: 4000 });
    notices.handle({ ...listening, workspace: "api" });
    ports.ports = [row({ guest_port: 4000 })];
    notices.handle(portsChanged);
    await settle();
    expect(keys().sort()).toEqual(["listening:api:3000", "listening:web:4000"]);
  });

  it("stays when the list cannot be read", async () => {
    notices = new EnvironmentNotices(new InAppNotifier(center), () => true, {
      GET: vi.fn(() => Promise.reject(new Error("offline"))),
    } as never);
    notices.handle(listening);
    notices.handle(portsChanged);
    await settle();
    expect(keys()).toEqual(["listening:web:3000"]);
  });

  it("stays when the list answers with an error", async () => {
    notices = new EnvironmentNotices(new InAppNotifier(center), () => true, {
      GET: vi.fn(() => Promise.resolve({ data: undefined })),
    } as never);
    notices.handle(listening);
    notices.handle(portsChanged);
    await settle();
    expect(keys()).toEqual(["listening:web:3000"]);
  });

  it("asks nothing when no port notice is showing", async () => {
    const GET = vi.fn(() => Promise.resolve({ data: ports }));
    notices = new EnvironmentNotices(new InAppNotifier(center), () => true, {
      GET,
    } as never);
    expect(notices.handle(portsChanged)).toBe(true);
    await settle();
    expect(GET).not.toHaveBeenCalled();
  });
});

describe("events that are neither", () => {
  it.each([
    null,
    "text",
    { type: "oom_kill" },
    { ...envFailed, reason: 1 },
    { ...portFailed, host_port: "x" },
  ])("are ignored (%j)", (raw) => {
    expect(notices.handle(raw)).toBe(false);
    expect(center.items).toHaveLength(0);
  });
});

describe("the notice watcher", () => {
  it("turns both events from the stream into notices", () => {
    const watcher = new NoticeWatcher({ notifier: new InAppNotifier(center) });
    watcher.handle(envFailed);
    watcher.handle(portFailed);
    expect(center.items.map((n) => n.key)).toEqual([
      "env:web",
      "port:web:3000",
    ]);
  });

  describe("the port notice, by the stored switch", () => {
    const listening = {
      type: "workspace_port_listening",
      workspace: "web",
      guest_port: 3000,
      host_port: 3000,
    };
    const withSwitch = (on: boolean | null) =>
      ({
        ui: { notify_port_listening: on },
      }) as unknown as typeof globalSettings.view;

    it.each([
      ["nothing is loaded", null, 1],
      ["the switch is unset", withSwitch(null), 1],
      ["the switch is on", withSwitch(true), 1],
      ["the switch is off", withSwitch(false), 0],
    ])("when %s it raises %i notice(s)", (_, view, count) => {
      globalSettings.view = view;
      new NoticeWatcher({ notifier: new InAppNotifier(center) }).handle(
        listening,
      );
      expect(center.items).toHaveLength(count);
      globalSettings.view = null;
    });
  });
});
