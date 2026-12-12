// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { cleanCheck } from "#lib/testing/fake-workspaces.ts";
import { workspaces } from "./workspaces.svelte.ts";
import { UnsavedWorkStore } from "./unsaved-work.svelte.ts";

type Answer = Awaited<ReturnType<typeof workspaces.checkDelete>>;

const list = (items: string[]) => ({ items, more: 0 });
const repo = (dir: string, files: string[]) => ({
  dir,
  clean: files.length === 0,
  uncommitted: list(files),
  unpushed: list([]),
  stashes: list([]),
});

function pending() {
  const waiting: Array<(a: Answer) => void> = [];
  const check = () => new Promise<Answer>((resolve) => waiting.push(resolve));
  return { check, answer: (i: number, a: Answer) => waiting[i]!(a) };
}

describe("UnsavedWorkStore", () => {
  it("joins what the check could not look at into the problem, and keeps the counts", async () => {
    const store = new UnsavedWorkStore(async () => ({
      ok: true,
      value: cleanCheck("w", {
        repos: [repo("api", ["?? a"])],
        errors: ["web: unreadable", "docs: unreadable"],
      }),
    }));
    await store.refresh("w");
    expect(store.byDirectory).toEqual({ api: { files: 1, commits: 0 } });
    expect(store.problem).toBe("web: unreadable docs: unreadable");
    expect(store.status).toBe("idle");
  });

  it("drops a slow answer that a newer refresh has replaced", async () => {
    const p = pending();
    const store = new UnsavedWorkStore(p.check);
    const first = store.refresh("w");
    const second = store.refresh("w");
    p.answer(1, {
      ok: true,
      value: cleanCheck("w", { repos: [repo("api", ["?? new"])] }),
    });
    await second;
    p.answer(0, {
      ok: true,
      value: cleanCheck("w", { repos: [repo("api", ["?? a", "?? b"])] }),
    });
    await first;
    expect(store.byDirectory).toEqual({ api: { files: 1, commits: 0 } });
    expect(store.status).toBe("idle");
  });

  it("drops an answer that arrives after the workspace stopped", async () => {
    const p = pending();
    const store = new UnsavedWorkStore(p.check);
    const run = store.refresh("w");
    expect(store.status).toBe("checking");
    store.clear();
    p.answer(0, {
      ok: true,
      value: cleanCheck("w", { repos: [repo("api", ["?? a"])] }),
    });
    await run;
    expect(store.byDirectory).toEqual({});
    expect(store.problem).toBeNull();
    expect(store.status).toBe("idle");
  });
});
