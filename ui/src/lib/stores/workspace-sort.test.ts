// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it, vi } from "vitest";
import { SORT_KEY, type SortOrder } from "#lib/workspaces/list-view.ts";
import { WorkspaceSort } from "./workspace-sort.svelte.ts";

type Opts = {
  stored?: SortOrder | null;
  legacy?: string | null;
  view?: boolean;
  viewAfterLoad?: boolean;
  saveOk?: boolean;
};

function setup({
  stored = null,
  legacy = null,
  view = true,
  viewAfterLoad = view,
  saveOk = true,
}: Opts) {
  const data = new Map<string, string>();
  if (legacy !== null) data.set(SORT_KEY, legacy);
  const storage = {
    getItem: (k: string) => data.get(k) ?? null,
    removeItem: (k: string) => void data.delete(k),
  };
  const settings = {
    view: view ? { ui: { workspace_sort: stored } } : null,
    load: vi.fn(async () => {
      if (viewAfterLoad) settings.view = { ui: { workspace_sort: stored } };
      return viewAfterLoad;
    }),
    save: vi.fn(async () =>
      saveOk
        ? { ok: true as const }
        : { ok: false as const, message: "refused" },
    ),
  };
  const store = new WorkspaceSort(
    settings as unknown as ConstructorParameters<typeof WorkspaceSort>[0],
    () => storage,
  );
  return { store, settings, data };
}

const saved = (s: ReturnType<typeof setup>) =>
  s.settings.save.mock.calls.map((c) => (c as unknown[])[0]);

describe("WorkspaceSort", () => {
  it("starts by name with nothing stored anywhere, and saves nothing", async () => {
    const s = setup({});
    await s.store.init();
    expect(s.store.order).toBe("name");
    expect(saved(s)).toEqual([]);
  });

  it("takes the setting, and drops the browser's older copy", async () => {
    const s = setup({ stored: "created", legacy: "status" });
    await s.store.init();
    expect(s.store.order).toBe("created");
    expect(saved(s)).toEqual([]);
    expect(s.data.has(SORT_KEY)).toBe(false);
  });

  it("carries the browser's order into the empty setting once", async () => {
    const s = setup({ legacy: "status" });
    await s.store.init();
    expect(s.store.order).toBe("status");
    expect(saved(s)).toEqual([{ ui: { workspace_sort: "status" } }]);
    expect(s.data.has(SORT_KEY)).toBe(false);
  });

  it("keeps the browser's copy when the save fails", async () => {
    const s = setup({ legacy: "created", saveOk: false });
    await s.store.init();
    expect(s.store.order).toBe("created");
    expect(s.data.get(SORT_KEY)).toBe("created");
  });

  it("ignores a stored value that is not an order", async () => {
    const s = setup({ legacy: "nonsense" });
    await s.store.init();
    expect(s.store.order).toBe("name");
    expect(saved(s)).toEqual([]);
  });

  it("reads the settings when they are not loaded yet", async () => {
    const s = setup({ stored: "status", view: false, viewAfterLoad: true });
    await s.store.init();
    expect(s.settings.load).toHaveBeenCalledWith(true);
    expect(s.store.order).toBe("status");
  });

  it("does not read them again when they are loaded", async () => {
    const s = setup({ stored: "status" });
    await s.store.init();
    expect(s.settings.load).not.toHaveBeenCalled();
  });

  it("shows the browser's order, untouched, while the settings can't be read", async () => {
    const s = setup({ legacy: "created", view: false, viewAfterLoad: false });
    await s.store.init();
    expect(s.store.order).toBe("created");
    expect(saved(s)).toEqual([]);
    expect(s.data.get(SORT_KEY)).toBe("created");
  });

  it("stays by name when the settings can't be read and nothing is stored", async () => {
    const s = setup({ view: false, viewAfterLoad: false });
    await s.store.init();
    expect(s.store.order).toBe("name");
  });

  it("applies a chosen order at once and saves it, even if the save fails", async () => {
    const s = setup({ saveOk: false });
    await s.store.choose("status");
    expect(s.store.order).toBe("status");
    expect(saved(s)).toEqual([{ ui: { workspace_sort: "status" } }]);
  });
});
