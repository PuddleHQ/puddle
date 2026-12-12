// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import { stubApi } from "#lib/testing/stub-api.ts";
import {
  WorkspaceUsageStore,
  type WorkspaceUsage,
} from "#lib/stores/workspace-usage.svelte.ts";
import { settle } from "#lib/testing/settle.ts";
import ResourcesCard from "./ResourcesCard.svelte";
import WorkspaceRow from "./WorkspaceRow.svelte";
import { diskLabel, rootDiskLabel } from "#lib/workspaces/model.ts";

vi.mock("$app/navigation", () => ({ goto: vi.fn() }));

afterEach(cleanup);

const base: WorkspaceUsage = {
  running: true,
  cpus: 4,
  cpu_percent: 150,
  memory: { used_mib: 1536, total_mib: 4096 },
  root_disk: { used_mib: 2048, total_mib: 8100 },
};

async function show(
  status: "running" | "stopped",
  usage: WorkspaceUsage,
  over = {},
) {
  const store = new WorkspaceUsageStore(
    stubApi<"GET">({ GET: async () => ({ data: usage }) }),
    60_000,
  );
  render(ResourcesCard, {
    props: {
      workspace: workspace("demo", {
        status,
        memory_mib: 4096,
        disk_size_mib: 10240,
        disk_used_mib: 5120,
        root_disk_size_mib: 8192,
        root_disk_used_mib: 4096,
        ...over,
      }),
      store,
    },
  } as never);
  await settle();
}

const text = (id: string) => screen.getByTestId(id).textContent?.trim() ?? "";

describe("ResourcesCard", () => {
  it("shows bars with the guest's figures while running", async () => {
    await show("running", base);
    expect(text("cpu-text")).toBe("38 % of 4 vCPUs");
    expect(text("memory-text")).toBe("1.5 GiB of 4 GiB");
    // The live figure is the guest's, of the disk's configured size (not the guest's 8100).
    expect(text("root-text")).toBe("2 GiB of 8 GiB used");
    expect(screen.getAllByRole("progressbar")).toHaveLength(4);
    expect(text("volume-text")).toContain(
      "(on this computer; drops after Reclaim space)",
    );
  });

  it("waits for the guest when memory is not reported yet", async () => {
    await show("running", { ...base, memory: null });
    expect(text("memory-text")).toBe("Waiting");
  });

  it("says not available for a missing CPU figure and shows the last root disk figure while the guest has not reported", async () => {
    await show("running", { ...base, cpu_percent: null, root_disk: null });
    expect(text("cpu-text")).toBe("Not available");
    expect(text("root-text")).toBe("4 GiB of 8 GiB used");
  });

  it("shows configured sizes and no live bars when stopped", async () => {
    await show("stopped", {
      ...base,
      running: false,
      cpu_percent: null,
      memory: null,
      root_disk: null,
    });
    expect(text("cpu-text")).toBe("Off, 4 vCPUs");
    expect(text("memory-text")).toBe("Off, 4 GiB");
    // Only the disks the host can still measure keep a bar.
    expect(screen.queryByLabelText("CPU use")).toBeNull();
    expect(screen.queryByLabelText("Memory use")).toBeNull();
    expect(text("root-text")).toBe("4 GiB of 8 GiB used");
  });

  it("says not available for a root disk neither the guest nor the host can measure", async () => {
    await show(
      "running",
      { ...base, root_disk: null },
      {
        root_disk_size_mib: null,
        root_disk_used_mib: null,
      },
    );
    expect(text("root-text")).toBe("Not available");
    expect(screen.queryByLabelText("Root disk use")).toBeNull();
  });

  it("words a stopped workspace's root disk figure as the last reading, and a running one as live", async () => {
    const reading = { root_disk_read_at: Date.now() - 2 * 86_400_000 };
    await show("stopped", base, reading);
    expect(text("root-text")).toBe(
      "4 GiB of 8 GiB used, last reading 2 days ago",
    );
    cleanup();
    await show(
      "running",
      { ...base, root_disk: { used_mib: 241, total_mib: 8192 } },
      reading,
    );
    expect(text("root-text")).toBe("241 MiB of 8 GiB used");
  });

  it("says the figures the settings page and the list say, from one record", async () => {
    const record = {
      root_disk_size_mib: 16_384,
      root_disk_used_mib: 241,
      disk_size_mib: 32_768,
      disk_used_mib: 306,
    };
    // The guest's live figure is the one the host recorded: no other number on any screen.
    await show(
      "running",
      { ...base, root_disk: { used_mib: 241, total_mib: 16_100 } },
      record,
    );
    expect(text("root-text")).toBe("241 MiB of 16 GiB used");
    expect(text("root-text")).toBe(rootDiskLabel(workspace("demo", record)));
    expect(text("volume-text")).toContain("306 MiB of 32 GiB used");
    expect(diskLabel(workspace("demo", record))).toBe("306 MiB of 32 GiB used");
    cleanup();
    render(WorkspaceRow, {
      props: {
        workspace: workspace("demo", record),
        now: 10_000_000,
        onStart() {},
        onStop() {},
        onConnect() {},
        onRename() {},
        onDelete() {},
        onDismiss() {},
      },
    } as never);
    expect(screen.getByRole("article")).toHaveTextContent("306 MiB / 32 GiB");
  });
});
