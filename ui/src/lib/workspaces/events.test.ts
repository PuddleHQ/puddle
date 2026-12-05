// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { asWorkspaceEvent } from "./events.ts";

describe("asWorkspaceEvent", () => {
  it("accepts the events the workspace screens use", () => {
    const status = {
      type: "status_changed",
      workspace: "w",
      status: "running",
    };
    const oom = { type: "oom_kill", workspace: "w", pid: 7, process: "node" };
    const progress = {
      type: "workspace_progress",
      workspace: "w",
      step: "cloning",
      detail: null,
    };
    expect(asWorkspaceEvent(status)).toEqual(status);
    expect(asWorkspaceEvent(oom)).toEqual(oom);
    const disk = {
      type: "disk_nearly_full",
      workspace: "w",
      disk: "root",
      percent: 96,
    };
    expect(asWorkspaceEvent(disk)).toEqual(disk);
    expect(asWorkspaceEvent(progress)).toEqual(progress);
  });

  it("accepts each state of the tool install and rejects a malformed one", () => {
    const states = [
      { phase: "installing", done: 0, total: 2, tools: ["node"] },
      { phase: "ready" },
      { phase: "failed", tools: ["node"], waiting_on: [] },
    ];
    for (const state of states) {
      const event = { type: "workspace_tools", workspace: "w", state };
      expect(asWorkspaceEvent(event)).toEqual(event);
    }
    for (const state of [
      null,
      { phase: "other" },
      { phase: "installing", done: "1", total: 2, tools: [] },
      { phase: "installing", done: 1, total: 2, tools: [1] },
      { phase: "failed", tools: [] },
    ]) {
      expect(
        asWorkspaceEvent({ type: "workspace_tools", workspace: "w", state }),
      ).toBeNull();
    }
  });

  it("accepts a change to a workspace's list of repositories", () => {
    const changed = { type: "workspace_repositories_changed", workspace: "w" };
    expect(asWorkspaceEvent(changed)).toEqual(changed);
  });

  it.each([
    null,
    undefined,
    "text",
    42,
    {},
    { type: "status_changed" },
    { type: "status_changed", workspace: "w" },
    { type: "status_changed", workspace: 1, status: "running" },
    { type: "oom_kill", workspace: "w", pid: "7", process: "node" },
    { type: "oom_kill", workspace: "w", pid: 7 },
    { type: "disk_nearly_full", workspace: "w", disk: "root" },
    { type: "disk_nearly_full", workspace: "w", disk: "home", percent: 96 },
    { type: "workspace_progress", workspace: "w" },
    { type: "pending_opened", workspace: "w" },
    { type: "rules_changed" },
  ])("ignores %j", (raw) => {
    expect(asWorkspaceEvent(raw)).toBeNull();
  });
});

describe("asWorkspaceEvent values", () => {
  it("rejects a status or step this page does not know", () => {
    expect(
      asWorkspaceEvent({
        type: "status_changed",
        workspace: "w",
        status: "hibernating",
      }),
    ).toBeNull();
    expect(
      asWorkspaceEvent({
        type: "workspace_progress",
        workspace: "w",
        step: "warming",
        detail: null,
      }),
    ).toBeNull();
  });
});
