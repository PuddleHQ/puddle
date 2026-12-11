// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import {
  WORKSPACE_SETTINGS,
  isWorkspaceSetting,
  searchWorkspaceSettings,
  workspaceSettingHref,
} from "./settings-search.ts";

const ids = (q: string) => searchWorkspaceSettings(q).map((s) => s.id);

describe("the workspace settings search", () => {
  it("lists every setting once", () => {
    const all = WORKSPACE_SETTINGS.map((s) => s.id);
    expect(new Set(all).size).toBe(all.length);
  });

  it("finds a setting by its name, by a word that is not in it, and by its page", () => {
    expect(ids("memory")).toEqual(["ws-memory"]);
    expect(ids("vpn")).toContain("ws-local-company_network");
    expect(ids("reclaim")).toEqual(["ws-disk-space"]);
    expect(ids("credentials")).toContain("ws-capture");
  });

  it("needs every word typed, ignores case, and finds nothing for an empty box", () => {
    expect(ids("DISK full")).toEqual(
      expect.arrayContaining(["ws-root-disk", "ws-disk"]),
    );
    expect(ids("memory nonsense")).toEqual([]);
    expect(ids("   ")).toEqual([]);
  });

  it("links a result to its page of the workspace and the setting on it", () => {
    const href = (id: string) => {
      const hit = WORKSPACE_SETTINGS.find((s) => s.id === id);
      return hit && workspaceSettingHref("w-1", hit);
    };
    expect(href("ws-memory")).toBe("/workspaces/w-1/settings#ws-memory");
    expect(href("ws-capture")).toBe(
      "/workspaces/w-1/settings/credentials#ws-capture",
    );
    expect(href("ws-local-loopback")).toBe(
      "/workspaces/w-1/network#ws-local-loopback",
    );
    expect(href("ws-ports-auto-forward")).toBe(
      "/workspaces/w-1/settings/ports#ws-ports-auto-forward",
    );
  });

  it("knows which ids are settings of a part", () => {
    expect(isWorkspaceSetting("general", "ws-memory")).toBe(true);
    expect(isWorkspaceSetting("editor", "ws-memory")).toBe(false);
    expect(isWorkspaceSetting("general", "details")).toBe(false);
  });
});
