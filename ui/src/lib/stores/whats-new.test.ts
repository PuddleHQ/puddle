// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it, vi } from "vitest";
import { WhatsNew } from "./whats-new.svelte.ts";

type Opts = {
  version?: string | null;
  shown?: string | null;
  last?: string | null;
  view?: boolean;
  viewAfterLoad?: boolean;
  /** The first-run flow's answer: through, not through, or Puddle can't say (null) or throws. */
  setUp?: boolean | null | "throws";
};

function setup({
  version = "0.3.0",
  shown = version,
  last = null,
  view = true,
  viewAfterLoad = view,
  setUp = true,
}: Opts) {
  const get = vi.fn(async () => {
    if (setUp === "throws") throw new Error("offline");
    return { data: setUp === null ? undefined : { completed: setUp } };
  });
  const aboutLoad = vi.fn(async () => {});
  const about = { load: aboutLoad, version, shown };
  const settings = {
    view: view ? { ui: { last_seen_version: last } } : null,
    load: vi.fn(async () => {
      if (viewAfterLoad) settings.view = { ui: { last_seen_version: last } };
      return viewAfterLoad;
    }),
    save: vi.fn(async () => ({ ok: true as const })),
  };
  const store = new WhatsNew(
    about as unknown as ConstructorParameters<typeof WhatsNew>[0],
    settings as unknown as ConstructorParameters<typeof WhatsNew>[1],
    { GET: get } as unknown as ConstructorParameters<typeof WhatsNew>[2],
  );
  return { store, settings, aboutLoad, get };
}

const saved = (s: ReturnType<typeof setup>) =>
  s.settings.save.mock.calls.map((c) => (c as unknown[])[0]);

describe("WhatsNew", () => {
  it("shows nothing on a fresh install (first run not through) and remembers the version", async () => {
    const s = setup({ last: null, setUp: false });
    await s.store.check();
    expect(s.get).toHaveBeenCalledWith("/api/first-run");
    expect(s.store.announced).toBeNull();
    expect(saved(s)).toEqual([{ ui: { last_seen_version: "0.3.0" } }]);
  });

  it("announces the first upgrade from a build that stored no version, and remembers it", async () => {
    const s = setup({ last: null, setUp: true });
    await s.store.check();
    expect(s.store.announced).toBe("0.3.0");
    expect(saved(s)).toEqual([{ ui: { last_seen_version: "0.3.0" } }]);
  });

  it("does nothing, and asks again next launch, when it can't tell a fresh install from an upgrade", async () => {
    for (const setUp of [null, "throws"] as const) {
      const s = setup({ last: null, setUp });
      await s.store.check();
      expect(s.store.announced).toBeNull();
      expect(saved(s)).toEqual([]);
    }
  });

  it("shows nothing for the same version and saves nothing", async () => {
    const s = setup({ last: "0.3.0" });
    await s.store.check();
    expect(s.store.announced).toBeNull();
    expect(saved(s)).toEqual([]);
  });

  it("announces a newer version once: recorded at once, gone after dismissing, not again on the next launch", async () => {
    const s = setup({ last: "0.2.1" });
    await s.store.check();
    expect(s.store.announced).toBe("0.3.0");
    expect(saved(s)).toEqual([{ ui: { last_seen_version: "0.3.0" } }]);
    s.store.dismiss();
    expect(s.store.announced).toBeNull();
    // The next launch reads what was saved.
    const next = setup({ last: "0.3.0" });
    await next.store.check();
    expect(next.store.announced).toBeNull();
  });

  it("checks once per window", async () => {
    const s = setup({ last: "0.2.1" });
    await s.store.check();
    await s.store.check();
    expect(s.aboutLoad).toHaveBeenCalledTimes(1);
    expect(saved(s)).toHaveLength(1);
  });

  it("shows nothing for a downgrade, and remembers the older version", async () => {
    const s = setup({ last: "0.4.0" });
    await s.store.check();
    expect(s.store.announced).toBeNull();
    expect(saved(s)).toEqual([{ ui: { last_seen_version: "0.3.0" } }]);
  });

  it("says nothing for a build that was not stamped", async () => {
    const s = setup({ shown: "dev", last: "0.2.1" });
    await s.store.check();
    expect(s.store.announced).toBeNull();
    expect(saved(s)).toEqual([]);
  });

  it("says nothing when the version could not be read", async () => {
    const s = setup({ version: null, last: "0.2.1" });
    await s.store.check();
    expect(s.store.announced).toBeNull();
    expect(s.settings.load).not.toHaveBeenCalled();
  });

  it("reads the settings when they are not loaded yet, and gives up quietly when it can't", async () => {
    const late = setup({ view: false, viewAfterLoad: true, last: "0.2.1" });
    await late.store.check();
    expect(late.settings.load).toHaveBeenCalledWith(true);
    expect(late.store.announced).toBe("0.3.0");

    const never = setup({ view: false, viewAfterLoad: false });
    await never.store.check();
    expect(never.store.announced).toBeNull();
    expect(saved(never)).toEqual([]);
  });
});
