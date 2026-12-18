// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import type { WorkspaceUsage } from "#lib/stores/workspace-usage.svelte.ts";
import { cpuBar, figureBar, percent, vcpus } from "./usage.ts";

const usage = (over: Partial<WorkspaceUsage> = {}): WorkspaceUsage => ({
  running: true,
  cpus: 4,
  cpu_percent: 150,
  memory: null,
  root_disk: null,
  ...over,
});

describe("percent", () => {
  it("rounds and stays within 0 to 100", () => {
    expect(percent(1, 3)).toBe(33);
    expect(percent(5, 4)).toBe(100);
    expect(percent(-1, 4)).toBe(0);
    expect(percent(1, 0)).toBeNull();
  });
});

describe("cpuBar", () => {
  it("is the share of every vCPU", () => {
    expect(cpuBar(usage())).toEqual({ percent: 38, label: "38 % of 4 vCPUs" });
    expect(cpuBar(usage({ cpus: 1, cpu_percent: 100 }))?.label).toBe(
      "100 % of 1 vCPU",
    );
  });
  it("is missing without a CPU figure or a vCPU count", () => {
    expect(cpuBar(usage({ cpu_percent: null }))).toBeNull();
    expect(cpuBar(usage({ cpus: 0 }))).toBeNull();
  });
});

describe("figureBar", () => {
  it("says used of total with the share", () => {
    expect(figureBar({ used_mib: 1536, total_mib: 4096 })).toEqual({
      percent: 38,
      label: "1.5 GiB of 4 GiB",
    });
  });
  it("is missing when the figure is", () => {
    expect(figureBar(null)).toBeNull();
  });
});

it("counts vCPUs in the singular and plural", () => {
  expect(vcpus(1)).toBe("1 vCPU");
  expect(vcpus(2)).toBe("2 vCPUs");
});
