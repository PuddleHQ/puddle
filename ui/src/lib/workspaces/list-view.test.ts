// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import {
  filterWorkspaces,
  forgetLegacySort,
  isSortOrder,
  legacySort,
  orderWorkspaces,
  SORT_KEY,
} from "./list-view.ts";

const names = (list: { name: string }[]) => list.map((w) => w.name);

const list = [
  workspace("delta", { status: "stopped", created_at: 30 }),
  workspace("alpha", { status: "running", created_at: 10 }),
  workspace("charlie", { status: "running", created_at: 40 }),
  workspace("bravo", { status: "crashed", created_at: 20 }),
];

describe("filterWorkspaces", () => {
  it("keeps everything for an empty or blank filter, as a copy", () => {
    expect(names(filterWorkspaces(list, ""))).toEqual(names(list));
    expect(names(filterWorkspaces(list, "  "))).toEqual(names(list));
    expect(filterWorkspaces(list, "")).not.toBe(list);
  });

  it("matches the name, ignoring case", () => {
    expect(names(filterWorkspaces(list, "ALP"))).toEqual(["alpha"]);
  });

  it("matches a repository address of any of the repositories", () => {
    const two = workspace("multi", {
      repositories: [
        {
          entry: "e1",
          url: "https://github.com/acme/one.git",
          directory: "one",
          branch: null,
        },
        {
          entry: "e2",
          url: "https://github.com/other/second.git",
          directory: "second",
          branch: null,
        },
      ],
    });
    expect(names(filterWorkspaces([...list, two], "other/second"))).toEqual([
      "multi",
    ]);
    expect(names(filterWorkspaces(list, "acme/bravo"))).toEqual(["bravo"]);
  });

  it("needs every word, in any order", () => {
    expect(names(filterWorkspaces(list, "acme delta"))).toEqual(["delta"]);
    expect(filterWorkspaces(list, "acme nothing")).toEqual([]);
  });

  it("copes with a workspace that has no repository", () => {
    const bare = workspace("bare", { repositories: [] });
    expect(names(filterWorkspaces([bare], "bar"))).toEqual(["bare"]);
  });
});

describe("orderWorkspaces", () => {
  it("sorts by name", () => {
    expect(names(orderWorkspaces(list, "name"))).toEqual([
      "alpha",
      "bravo",
      "charlie",
      "delta",
    ]);
  });

  it("puts running first, each group by name", () => {
    expect(names(orderWorkspaces(list, "status"))).toEqual([
      "alpha",
      "charlie",
      "bravo",
      "delta",
    ]);
  });

  it("puts the newest created first, equal times by name", () => {
    const tied = [...list, workspace("aardvark", { created_at: 40 })];
    expect(names(orderWorkspaces(tied, "created"))).toEqual([
      "aardvark",
      "charlie",
      "delta",
      "bravo",
      "alpha",
    ]);
  });

  it("leaves its input alone", () => {
    const before = names(list);
    orderWorkspaces(list, "created");
    expect(names(list)).toEqual(before);
  });
});

describe("the order an older build kept in the browser", () => {
  const fake = (initial: string | null) => {
    const data = new Map<string, string>();
    if (initial !== null) data.set(SORT_KEY, initial);
    return {
      data,
      getItem: (k: string) => data.get(k) ?? null,
      removeItem: (k: string) => void data.delete(k),
    };
  };

  it("knows its orders", () => {
    expect(isSortOrder("created")).toBe(true);
    expect(isSortOrder("size")).toBe(false);
    expect(isSortOrder(null)).toBe(false);
  });

  it("reads a stored order and nothing else", () => {
    expect(legacySort(fake("status"))).toBe("status");
    expect(legacySort(fake("nonsense"))).toBeNull();
    expect(legacySort(fake(null))).toBeNull();
    expect(legacySort(undefined)).toBeNull();
  });

  it("forgets the stored order", () => {
    const storage = fake("created");
    forgetLegacySort(storage);
    expect(storage.data.has(SORT_KEY)).toBe(false);
    expect(() => forgetLegacySort(undefined)).not.toThrow();
  });

  it("survives storage that throws", () => {
    const broken = {
      getItem: () => {
        throw new Error("blocked");
      },
      removeItem: () => {
        throw new Error("blocked");
      },
    };
    expect(legacySort(broken)).toBeNull();
    expect(() => forgetLegacySort(broken)).not.toThrow();
  });
});
