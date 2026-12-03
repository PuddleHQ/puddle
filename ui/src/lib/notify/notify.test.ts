// SPDX-License-Identifier: AGPL-3.0-or-later
import { beforeEach, describe, expect, it } from "vitest";
import { report } from "#lib/testing/fake-network.ts";
import { FakeSource } from "#lib/testing/fake-inbox.ts";
import { InAppNotifier } from "./notifier.ts";
import { NoticeCenter, type NoticeInput } from "./notices.svelte.ts";
import { NoticeWatcher } from "./watcher.ts";

const sample = (key: string, title = key): NoticeInput => ({
  key,
  tone: "info",
  title,
});

describe("NoticeCenter", () => {
  it("adds, replaces a notice with the same key, dismisses, resolves and clears", () => {
    let t = 10;
    const c = new NoticeCenter(() => t++);
    const a = c.add(sample("a"));
    c.add(sample("b"));
    t = 50;
    c.add(sample("a", "again"));
    expect(c.items.map((n) => [n.key, n.title, n.at])).toEqual([
      ["b", "b", 11],
      ["a", "again", 50],
    ]);
    c.dismiss(a);
    expect(c.items).toHaveLength(2);
    c.resolve("b");
    expect(c.items.map((n) => n.key)).toEqual(["a"]);
    const before = c.items;
    c.resolve("nothing");
    expect(c.items).toBe(before);
    c.clear();
    expect(c.items).toEqual([]);
  });

  it("replaces direction marks and control characters in what a workspace could have chosen, and cuts what is very long", () => {
    const c = new NoticeCenter();
    c.add({
      key: "a",
      tone: "info",
      title: "evil\u202Egnp.exe\u0007 repo",
      detail: `line one\nline two \u2066x${"y".repeat(5000)}`,
      action: { label: "Allow push for a\u202Eb", run: () => undefined },
    });
    const [n] = c.items;
    expect(n?.title).toBe("evil?gnp.exe? repo");
    expect(n?.detail?.startsWith("line one\nline two ?x")).toBe(true);
    expect(n?.detail?.length).toBeLessThan(1100);
    expect(n?.action?.label).toBe("Allow push for a?b");
  });

  it("keeps only the newest notices, dropping info ones before warnings", () => {
    const c = new NoticeCenter();
    c.add({ key: "warn-first", tone: "warning", title: "w" });
    for (let i = 0; i < 300; i += 1) {
      c.add({ key: `k${i}`, tone: "info", title: `t${i}` });
    }
    expect(c.items.length).toBeLessThanOrEqual(200);
    expect(c.items.some((n) => n.key === "warn-first")).toBe(true);
    expect(c.items.at(-1)?.key).toBe("k299");
  });

  it("keeps another family's warning when one workspace floods its own keys", () => {
    const c = new NoticeCenter();
    c.add({ key: "stop:web", tone: "warning", title: "web stopped" });
    for (let i = 0; i < 200; i += 1) {
      c.add({
        key: `unknown-token:evil:host${i}:openai_key`,
        tone: "warning",
        title: `h${i}`,
      });
    }
    c.add({
      key: "unknown-token:other:h:openai_key",
      tone: "warning",
      title: "o",
    });
    expect(c.items.some((n) => n.key === "stop:web")).toBe(true);
    expect(
      c.items.some((n) => n.key === "unknown-token:other:h:openai_key"),
    ).toBe(true);
    const evil = c.items.filter((n) => n.key.startsWith("unknown-token:evil:"));
    expect(evil.length).toBe(20);
    expect(evil.at(-1)?.key).toBe("unknown-token:evil:host199:openai_key");
  });

  it("scrubs every hidden character, in the confirm dialog too", () => {
    const c = new NoticeCenter();
    const dirty = "a\u2028b\u00adc\u{e0041}d\u180ee\u3164f";
    c.add({
      key: "k",
      tone: "warning",
      title: dirty,
      action: {
        label: dirty,
        run: () => {},
        confirm: {
          title: dirty,
          summary: dirty,
          detail: dirty,
          confirmLabel: dirty,
        },
      },
    });
    const n = c.items[0];
    const clean = "a?b?c?d?e?f";
    expect(n?.title).toBe(clean);
    expect(n?.action?.label).toBe(clean);
    expect(n?.action?.confirm).toEqual({
      title: clean,
      summary: clean,
      detail: clean,
      confirmLabel: clean,
    });
  });

  it("uses the clock when none is given", () => {
    const c = new NoticeCenter();
    c.add(sample("a"));
    expect(c.items[0]?.at).toBeGreaterThan(1_000_000_000_000);
  });
});

describe("InAppNotifier", () => {
  it("puts notices in the list and takes them out", () => {
    const c = new NoticeCenter();
    const n = new InAppNotifier(c);
    n.notify(sample("a"));
    expect(c.items).toHaveLength(1);
    n.resolve("a");
    expect(c.items).toHaveLength(0);
  });
  it("defaults to the shared list", () => {
    expect(() => new InAppNotifier()).not.toThrow();
  });
});

describe("NoticeWatcher", () => {
  let source: FakeSource;
  let center: NoticeCenter;
  let list: unknown;
  let listFails: boolean;
  const api = {
    GET: async () => {
      if (listFails) throw new Error("down");
      return list === null
        ? { response: { status: 500 } }
        : { data: list, response: { status: 200 } };
    },
  };
  const settle = () => new Promise((r) => setTimeout(r, 0));
  const make = () =>
    new NoticeWatcher({
      source,
      notifier: new InAppNotifier(center),
      api: api as never,
    });
  const status = (workspace: string, s: string) =>
    ({ type: "status_changed", workspace, status: s }) as const;
  const keys = () => center.items.map((n) => n.key);

  beforeEach(() => {
    source = new FakeSource();
    center = new NoticeCenter();
    listFails = false;
    list = {
      workspaces: [
        { id: "web", name: "web", status: "running" },
        { name: "docs", status: "stopped" },
      ],
    };
  });

  it("says a workspace ran out of memory, naming the process, with a link to its settings", () => {
    const w = make();
    w.handle({
      type: "oom_kill",
      workspace: "my web",
      pid: 42,
      process: "<b>node</b>",
    });
    const [n] = center.items;
    expect(n?.title).toBe("my web ran out of memory and a process was killed.");
    expect(n?.detail).toContain("<b>node</b> (process 42)");
    expect(n?.link?.href).toBe("/workspaces/my%20web/settings");
  });

  it("says a disk is nearly full, which one and how full, with a link to the workspace", () => {
    const w = make();
    w.handle({
      type: "disk_nearly_full",
      workspace: "my web",
      disk: "root",
      percent: 96,
    });
    w.handle({
      type: "disk_nearly_full",
      workspace: "my web",
      disk: "volume",
      percent: 100,
    });
    expect(keys()).toEqual(["disk:my web:root", "disk:my web:volume"]);
    const [root, volume] = center.items;
    expect(root?.title).toBe("my web: the root disk is 96 % full.");
    expect(root?.detail).toContain("reset the root disk");
    expect(volume?.title).toBe("my web: the volume is 100 % full.");
    expect(volume?.detail).toContain("cannot grow");
    expect(root?.link?.href).toBe("/workspaces/my%20web");
  });

  it("says direct SSH failed with the reason, and withdraws that once the workspace stops", () => {
    const w = make();
    w.handle({
      type: "workspace_ssh_failed",
      workspace: "my web",
      reason: "direct SSH has no endpoint (address in use).",
    });
    const [n] = center.items;
    expect(n?.title).toBe("Direct SSH to my web failed.");
    expect(n?.detail).toContain("address in use");
    expect(n?.link?.href).toBe("/workspaces/my%20web");
    w.handle({ type: "workspace_ssh_failed", workspace: "my web", reason: 4 });
    expect(center.items).toHaveLength(1);
    w.handle(status("my web", "stopped"));
    expect(keys()).toEqual([]);
  });

  it("withdraws the SSH notice when the endpoint accepts again, and only that workspace's", () => {
    const w = make();
    const failed = (workspace: string) => ({
      type: "workspace_ssh_failed",
      workspace,
      reason:
        "the SSH endpoint could not accept a connection (x); it keeps trying",
    });
    w.handle(failed("web"));
    w.handle(failed("api"));
    w.handle({ type: "workspace_ssh_recovered", workspace: "web" });
    expect(keys()).toEqual(["ssh:api"]);
    w.handle({ type: "workspace_ssh_recovered", workspace: 7 });
    expect(keys()).toEqual(["ssh:api"]);
  });

  it("calls a stop nobody asked for unexpected, from the seeded list", async () => {
    const w = make();
    w.start();
    await settle();
    source.emit(status("web", "stopped"));
    expect(keys()).toEqual(["stop:web"]);
    expect(center.items[0]?.title).toBe("web stopped without being asked to.");
    source.emit(status("web", "running"));
    expect(keys()).toEqual([]);
  });

  it("does not call a stop unexpected when it was asked for, or draining, or for a workspace not seen", async () => {
    const w = make();
    w.start();
    await settle();
    source.emit({
      type: "workspace_progress",
      workspace: "web",
      step: "stopping",
      detail: null,
    });
    source.emit(status("web", "stopped"));
    source.emit(status("web", "running"));
    source.emit(status("web", "draining"));
    source.emit(status("web", "stopped"));
    source.emit(status("never-seen", "stopped"));
    source.emit({
      type: "workspace_progress",
      workspace: "web",
      step: "cloning",
      detail: null,
    });
    source.emit({
      type: "workspace_progress",
      workspace: "web",
      step: "removing",
      detail: null,
    });
    expect(keys()).toEqual([]);
    // Starting clears the expectation: the next stop is a surprise again.
    source.emit(status("web", "starting"));
    source.emit(status("web", "running"));
    source.emit(status("web", "stopped"));
    expect(keys()).toEqual(["stop:web"]);
  });

  it("reports a crash, and ignores events it has no use for", async () => {
    const w = make();
    w.handle(status("docs", "crashed"));
    expect(center.items[0]).toMatchObject({
      key: "stop:docs",
      title: "docs crashed.",
    });
    w.handle({ type: "rules_changed" });
    w.handle({ type: "network_changed", epoch: 1 });
    w.handle(null);
    expect(center.items).toHaveLength(1);
  });

  it("reports a workspace that cannot start for lack of a volume", () => {
    const w = make();
    w.handle(status("docs", "volume_missing"));
    expect(center.items[0]).toMatchObject({
      key: "stop:docs",
      title: "docs can't start: its disk is missing.",
    });
    w.handle(status("docs", "running"));
    expect(center.items).toHaveLength(0);
  });

  it("keeps a newer event over the list it reads later, and survives a failing list", async () => {
    const w = make();
    w.handle(status("web", "stopped"));
    await w.seed();
    w.handle(status("web", "running"));
    w.handle(status("web", "stopped"));
    expect(keys()).toEqual(["stop:web"]);
    list = null;
    await w.seed();
    listFails = true;
    await w.seed();
  });

  it("re-reads the list after a resync and stops listening when stopped", async () => {
    const w = make();
    const stop = w.start();
    await settle();
    list = { workspaces: [{ id: "late", name: "late", status: "running" }] };
    source.resync();
    await settle();
    source.emit(status("late", "stopped"));
    expect(keys()).toEqual(["stop:late"]);
    stop();
    source.emit(status("web", "stopped"));
    expect(keys()).toEqual(["stop:late"]);
  });

  it("takes the listed statuses as the truth after a resync, so a stop is judged against them", async () => {
    const w = make();
    w.start();
    await settle();
    // The page last heard "stopped"; the start that followed was missed with the stream.
    source.emit(status("web", "stopped"));
    list = { workspaces: [{ id: "web", name: "web", status: "running" }] };
    source.resync();
    await settle();
    source.emit(status("web", "stopped"));
    expect(keys()).toEqual(["stop:web"]);
  });

  it("keeps an expected stop when a resync's list read began before the events that announced it", async () => {
    const w = make();
    w.start();
    await settle();
    list = { workspaces: [{ id: "web", name: "web", status: "running" }] };
    await w.seed(true);
    // The resync's read is held: it answers with the status from before the stop began.
    let answer: (v: unknown) => void = () => undefined;
    const held = new Promise((r) => (answer = r));
    const asked = api.GET;
    api.GET = (() => held) as never;
    const resync = w.seed(true);
    api.GET = asked;
    source.emit({
      type: "workspace_progress",
      workspace: "web",
      step: "stopping",
      detail: null,
    });
    source.emit(status("web", "draining"));
    answer({
      data: { workspaces: [{ id: "web", name: "web", status: "running" }] },
      response: { status: 200 },
    });
    await resync;
    source.emit(status("web", "stopped"));
    expect(keys()).toEqual([]);
  });

  it("forgets a stop that was announced but never happened once the list shows the workspace up", async () => {
    const w = make();
    w.start();
    await settle();
    source.emit({
      type: "workspace_progress",
      workspace: "web",
      step: "stopping",
      detail: null,
    });
    list = { workspaces: [{ id: "web", name: "web", status: "running" }] };
    source.resync();
    await settle();
    source.emit(status("web", "stopped"));
    expect(keys()).toEqual(["stop:web"]);
  });

  it("works without a stream", () => {
    const w = new NoticeWatcher({
      notifier: new InAppNotifier(center),
      api: api as never,
    });
    w.start()();
  });

  it("raises the network notice once per problem, withdraws it when it clears, and ignores no report", () => {
    const w = make();
    w.network(null);
    expect(center.items).toEqual([]);
    const bad = report();
    bad.proxy.pac_state = "unreachable";
    w.network(bad);
    const first = center.items[0];
    expect(first?.key).toBe("network");
    expect(first?.title).toMatch(/^Network trouble: The proxy script at/);
    expect(first?.link?.href).toBe("/settings/network-health");
    w.network(bad);
    expect(center.items[0]?.id).toBe(first?.id);
    bad.proxy.settings_error = "x";
    w.network(bad);
    expect(center.items[0]?.id).not.toBe(first?.id);
    w.network(report());
    expect(center.items).toEqual([]);
    w.network(bad);
    expect(center.items).toHaveLength(1);
  });

  it("uses the shared notifier and API when none is given", () => {
    expect(() => new NoticeWatcher()).not.toThrow();
  });
});
