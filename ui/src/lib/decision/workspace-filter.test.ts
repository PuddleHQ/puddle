// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import {
  INBOX_FILTER_KEY,
  loadInboxFilter,
  saveInboxFilter,
} from "./workspace-filter.ts";

const blocked = {
  getItem: () => {
    throw new Error("storage blocked");
  },
  setItem: () => {
    throw new Error("storage blocked");
  },
  removeItem: () => {},
};

describe("inbox filter storage", () => {
  it("reads as all workspaces when the storage throws", () => {
    expect(loadInboxFilter(blocked)).toBeNull();
  });

  it("does not throw when the storage refuses a write", () => {
    expect(() => saveInboxFilter(blocked, "w1")).not.toThrow();
  });

  it("reads back what was saved, and an empty value as all", () => {
    const map = new Map<string, string>();
    const storage = {
      getItem: (k: string) => map.get(k) ?? null,
      setItem: (k: string, v: string) => void map.set(k, v),
      removeItem: (k: string) => void map.delete(k),
    };
    saveInboxFilter(storage, "w1");
    expect(map.get(INBOX_FILTER_KEY)).toBe("w1");
    expect(loadInboxFilter(storage)).toBe("w1");
    saveInboxFilter(storage, null);
    expect(loadInboxFilter(storage)).toBeNull();
  });
});
