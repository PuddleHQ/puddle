// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it, vi } from "vitest";
import { SettingsSaver, tracked } from "./saver.svelte.ts";

type V = { ui: Record<string, unknown> };
type Outcome = { ok: true } | { ok: false; message: string };

function make(results: Outcome[] = []) {
  const patches: {
    ui?: Record<string, unknown>;
    layer?: Record<string, unknown>;
  }[] = [];
  const store = {
    view: {
      workspace_defaults: { local_toggles: {} },
      vscode_server: {},
      ui: {},
      tools: {},
      limits: {},
    } as never,
    save: vi.fn(async (patch: (typeof patches)[number]) => {
      patches.push(patch);
      if (patch.ui) Object.assign((store.view as never as V).ui, patch.ui);
      return results.shift() ?? { ok: true as const };
    }),
  };
  return { saver: new SettingsSaver(store as never), store, patches };
}

describe("the settings saver", () => {
  it("sends one edit, not the whole screen, and records that it was saved", async () => {
    const { saver, patches } = make();
    expect(await saver.apply("set-sound", { ui: { sound: true } })).toBe(true);
    expect(patches).toHaveLength(1);
    expect(patches[0]?.ui).toEqual({ sound: true });
    expect(saver.rows["set-sound"]).toMatchObject({ kind: "saved" });
  });

  it("undoes a saved change by sending the value that was there before", async () => {
    const { saver, patches } = make();
    await saver.apply(
      "set-sound",
      { ui: { sound: true } },
      { ui: { sound: false } },
    );
    expect(await saver.undo("set-sound")).toBe(true);
    expect(patches.at(-1)?.ui).toEqual({ sound: false });
    expect(saver.rows["set-sound"]).toMatchObject({
      kind: "saved",
      note: "Undone.",
    });
  });

  it("offers no Undo, and refuses it, once the setting holds another value", async () => {
    const { saver, store } = make();
    await saver.apply(
      "set-sound",
      { ui: { sound: true } },
      { ui: { sound: false } },
    );
    (store.view as never as V).ui["sound"] = "other-window";
    expect(await saver.undo("set-sound")).toBe(false);
    expect(store.save).toHaveBeenCalledTimes(1);
    expect(saver.rows["set-sound"]).toMatchObject({ kind: "failed" });
    await saver.apply(
      "set-sound",
      { ui: { sound: true } },
      { ui: { sound: false } },
    );
    (store.view as never as V).ui["sound"] = "again";
    // The answer arrives after the value moved on: nothing to put back.
    const late = make();
    const gate = Promise.withResolvers<void>();
    late.store.save.mockImplementationOnce(async () => {
      await gate.promise;
      (late.store.view as never as V).ui["sound"] = "elsewhere";
      return { ok: true as const };
    });
    const pending = late.saver.apply(
      "set-sound",
      { ui: { sound: true } },
      { ui: { sound: false } },
    );
    gate.resolve();
    await pending;
    expect(late.saver.rows["set-sound"]).toMatchObject({
      kind: "saved",
      undo: null,
    });
  });

  it("ignores the answer of an edit that a newer edit on the same row has replaced", async () => {
    const { saver, store } = make();
    const first = Promise.withResolvers<{ ok: true }>();
    const second = Promise.withResolvers<{ ok: true }>();
    store.save
      .mockImplementationOnce(() => first.promise)
      .mockImplementationOnce(() => second.promise);
    const one = saver.apply("set-sound", { ui: { sound: true } });
    const two = saver.apply("set-sound", { ui: { sound: false } });
    first.resolve({ ok: true });
    expect(await one).toBe(true);
    expect(saver.rows["set-sound"]).toEqual({ kind: "saving" });
    second.resolve({ ok: true });
    expect(await two).toBe(true);
    expect(saver.rows["set-sound"]).toMatchObject({ kind: "saved" });
  });

  it("keeps the refusal on the row and offers no Undo for a change that was not saved", async () => {
    const { saver } = make([{ ok: false, message: "No." }]);
    expect(await saver.apply("set-sound", { ui: { sound: true } })).toBe(false);
    expect(saver.rows["set-sound"]).toEqual({ kind: "failed", message: "No." });
    expect(await saver.undo("set-sound")).toBe(false);
  });

  it("says when a change applies only at the next start of a workspace", async () => {
    const { saver } = make();
    await saver.apply("set-memory", { layer: { memory: 4096 } });
    expect(saver.rows["set-memory"]).toMatchObject({
      note: "Applies when a workspace next starts.",
    });
    await saver.apply("set-sound", { ui: { sound: true } });
    expect(saver.rows["set-sound"]).toMatchObject({ note: null });
  });

  it("refuses while the settings are not loaded", async () => {
    const saver = new SettingsSaver({ view: null, save: vi.fn() } as never);
    expect(await saver.apply("set-sound", { ui: { sound: true } })).toBe(false);
    expect(saver.rows["set-sound"]).toMatchObject({ kind: "failed" });
  });

  it("forgets what a row said", async () => {
    const { saver } = make();
    await saver.apply("set-sound", { ui: { sound: true } });
    saver.clear("set-sound");
    expect(saver.rows["set-sound"]).toBeUndefined();
  });

  it("runs a change outside Settings, where there is no row to report on", async () => {
    expect(await tracked(undefined, "x", async () => ({ ok: true }))).toBe(
      true,
    );
    expect(
      await tracked(undefined, "x", async () => ({ ok: false, message: "no" })),
    ).toBe(false);
  });
});
