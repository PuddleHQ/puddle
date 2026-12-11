// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import {
  WORKSPACE_SETTINGS,
  isWorkspaceSetting,
  searchWorkspaceSettings,
  workspaceSettingHref,
} from "./settings-search.ts";
import { SETTINGS_SECTIONS } from "./tabs.ts";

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
      return hit && workspaceSettingHref("web-shop", hit);
    };
    expect(href("ws-memory")).toBe("/workspaces/web-shop/settings#ws-memory");
    expect(href("ws-capture")).toBe(
      "/workspaces/web-shop/settings/credentials#ws-capture",
    );
    expect(href("ws-local-loopback")).toBe(
      "/workspaces/web-shop/network#ws-local-loopback",
    );
    expect(href("ws-ports-auto-forward")).toBe(
      "/workspaces/web-shop/settings/ports#ws-ports-auto-forward",
    );
  });

  it("finds the Environment, Shell init and SSH agent pages by a phrase and opens the page", () => {
    const open = (q: string, id: string) => {
      const hit = searchWorkspaceSettings(q).find((s) => s.id === id);
      return hit && workspaceSettingHref("web-shop", hit);
    };
    expect(open("env vars", "page-environment")).toBe(
      "/workspaces/web-shop/settings/environment",
    );
    expect(open("init script", "page-shell-init")).toBe(
      "/workspaces/web-shop/settings/shell-init",
    );
    expect(open("ssh agent", "page-ssh-agent")).toBe(
      "/workspaces/web-shop/settings/ssh-agent",
    );
  });

  it("has one entry for each page of the tab that is not the table", () => {
    const pages = SETTINGS_SECTIONS.filter(
      (s) => !["", "credentials", "editor", "ports"].includes(s.slug),
    );
    expect(pages.map((s) => `page-${s.slug}`).sort()).toEqual(
      WORKSPACE_SETTINGS.filter((s) => s.id.startsWith("page-"))
        .map((s) => s.id)
        .sort(),
    );
  });

  it("knows which ids are settings of a part", () => {
    expect(isWorkspaceSetting("general", "ws-memory")).toBe(true);
    expect(isWorkspaceSetting("editor", "ws-memory")).toBe(false);
    expect(isWorkspaceSetting("general", "details")).toBe(false);
  });
});
