// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import WorkspaceRow from "./WorkspaceRow.svelte";

vi.mock("$app/navigation", () => ({ goto: vi.fn() }));

afterEach(cleanup);

const NOW = 10_000_000;

function mount(over: Record<string, unknown> = {}, w = workspace("demo")) {
  const calls = {
    start: vi.fn(),
    stop: vi.fn(),
    connect: vi.fn(),
    rename: vi.fn(),
    remove: vi.fn(),
    dismiss: vi.fn(),
  };
  render(WorkspaceRow, {
    props: {
      workspace: w,
      now: NOW,
      onStart: calls.start,
      onStop: calls.stop,
      onConnect: calls.connect,
      onRename: calls.rename,
      onDelete: calls.remove,
      onDismiss: calls.dismiss,
      ...over,
    },
  });
  return calls;
}

describe("WorkspaceRow", () => {
  it("is an article named by the workspace, linking to its page by id but showing only the name", () => {
    mount({}, workspace("my-site", { id: "w-4f9a1c" }));
    expect(
      screen.getByRole("article", { name: "my-site" }),
    ).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "my-site" })).toHaveAttribute(
      "href",
      "/workspaces/w-4f9a1c",
    );
    expect(screen.getByRole("article")).not.toHaveTextContent("w-4f9a1c");
  });

  it("shows state once, the short repository and the disk, without memory or age", () => {
    mount({}, workspace("demo", { created_at: NOW - 3_600_000 * 3 }));
    const row = screen.getByRole("article");
    expect(row).toHaveTextContent("acme/demo");
    expect(row).not.toHaveTextContent("https://github.com");
    expect(row).toHaveTextContent("2 GiB / 32 GiB");
    expect(row.querySelectorAll(".chip")).toHaveLength(1);
    expect(row).toHaveTextContent("Stopped");
    expect(row).not.toHaveTextContent("memory");
    expect(row).not.toHaveTextContent("hours ago");
  });

  it("keeps the full repository address as the hover text", () => {
    mount();
    expect(screen.getByText("acme/demo")).toHaveAttribute(
      "title",
      "https://github.com/acme/demo.git",
    );
  });

  it("flags the disks over the threshold in words, and nothing when none is", () => {
    mount(
      {},
      workspace("demo", {
        root_disk_size_mib: 4096,
        root_disk_used_mib: 3900,
        disk_used_mib: 32_000,
        disk_warnings: ["root", "volume"],
      }),
    );
    const row = screen.getByRole("article");
    expect(row).toHaveTextContent("Root disk 95 % full");
    expect(row).toHaveTextContent("Volume 97 % full");
    cleanup();
    mount({}, workspace("demo"));
    expect(screen.getByRole("article")).not.toHaveTextContent("% full");
  });

  it("offers one action: Start while down, Connect while running", () => {
    mount();
    expect(screen.getByRole("button", { name: "Start demo" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: /^Connect/ })).toBeNull();
    cleanup();
    const calls = mount({}, workspace("demo", { status: "running" }));
    expect(screen.queryByRole("button", { name: /^Start/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Connect to demo" }));
    expect(calls.connect).toHaveBeenCalledOnce();
  });

  it("opens the workspace's page from the menu", async () => {
    const { goto } = await import("$app/navigation");
    mount();
    await fireEvent.keyDown(
      screen.getByRole("button", { name: "More about demo" }),
      { key: "Enter" },
    );
    await fireEvent.click(
      await screen.findByRole("menuitem", { name: "Open details" }),
    );
    expect(goto).toHaveBeenCalledWith("/workspaces/w-demo");
  });

  it("opens the workspace's terminal tab from the menu", async () => {
    const { goto } = await import("$app/navigation");
    mount();
    await fireEvent.keyDown(
      screen.getByRole("button", { name: "More about demo" }),
      { key: "Enter" },
    );
    await fireEvent.click(
      await screen.findByRole("menuitem", { name: "Terminal of demo" }),
    );
    expect(goto).toHaveBeenCalledWith("/workspaces/w-demo/terminal");
  });

  it("asks to rename or delete the workspace from the menu, stopped or running", async () => {
    for (const status of ["stopped", "running"] as const) {
      const calls = mount({}, workspace("demo", { status }));
      for (const [item, call] of [
        ["Rename demo", calls.rename],
        ["Delete demo", calls.remove],
      ] as const) {
        await fireEvent.keyDown(
          screen.getByRole("button", { name: "More about demo" }),
          { key: "Enter" },
        );
        await fireEvent.click(
          await screen.findByRole("menuitem", { name: item }),
        );
        expect(call).toHaveBeenCalledOnce();
        expect(call.mock.calls[0]?.[0].name).toBe("demo");
      }
      cleanup();
    }
  });

  it("greys Rename while the workspace is being created and Delete while it is being deleted", async () => {
    for (const [busy, item, greyed] of [
      ["creating", "Rename demo", true],
      ["creating", "Delete demo", false],
      ["deleting", "Rename demo", true],
      ["deleting", "Delete demo", true],
    ] as const) {
      const calls = mount({}, workspace("demo", { busy }));
      await fireEvent.keyDown(
        screen.getByRole("button", { name: "More about demo" }),
        { key: "Enter" },
      );
      const entry = await screen.findByRole("menuitem", { name: item });
      expect(entry.hasAttribute("data-disabled"), `${busy} ${item}`).toBe(
        greyed,
      );
      await fireEvent.click(entry);
      expect(calls.rename).not.toHaveBeenCalled();
      expect(calls.remove).toHaveBeenCalledTimes(
        greyed || item.startsWith("Rename") ? 0 : 1,
      );
      cleanup();
    }
  });

  it("shows the branch after the repository, and nothing before one is known", () => {
    const w = workspace("demo");
    const withBranch = (branch: string | null) => ({
      ...w,
      repositories: w.repositories.map((r) => ({ ...r, branch })),
    });
    mount({}, withBranch("main"));
    expect(screen.getByRole("article")).toHaveTextContent("acme/demo main");
    cleanup();
    mount({}, withBranch(null));
    expect(screen.getByRole("article")).not.toHaveTextContent("main");
  });

  it("keeps Stop in the menu of a running workspace, and not of a stopped one", async () => {
    const calls = mount({}, workspace("demo", { status: "running" }));
    await fireEvent.keyDown(
      screen.getByRole("button", { name: "More about demo" }),
      { key: "Enter" },
    );
    await fireEvent.click(
      await screen.findByRole("menuitem", { name: "Stop demo" }),
    );
    expect(calls.stop).toHaveBeenCalledOnce();
    cleanup();
    mount();
    await fireEvent.keyDown(
      screen.getByRole("button", { name: "More about demo" }),
      { key: "Enter" },
    );
    await screen.findByRole("menuitem", { name: "Open details" });
    expect(screen.queryByRole("menuitem", { name: /^Stop/ })).toBeNull();
  });

  it("shows the first repository and how many more, or that there is none", () => {
    const repo = (n: string) => ({
      entry: `e-${n}`,
      url: `https://github.com/acme/${n}.git`,
      directory: n,
      branch: null,
    });
    mount({}, workspace("demo", { repositories: [repo("api")] }));
    expect(screen.getByRole("article")).not.toHaveTextContent("more");
    cleanup();
    mount(
      {},
      workspace("demo", {
        repositories: [repo("api"), repo("web"), repo("cli")],
      }),
    );
    expect(screen.getByRole("article")).toHaveTextContent(
      "acme/api and 2 more",
    );
    cleanup();
    mount({}, workspace("demo", { repositories: [] }));
    expect(screen.getByRole("article")).toHaveTextContent("No repository");
  });

  it("says which clone of how many is running", () => {
    const repositories = ["api", "web", "cli"].map((n) => ({
      entry: `e-${n}`,
      url: `https://github.com/acme/${n}.git`,
      directory: n,
      branch: null,
    }));
    mount(
      {
        progress: {
          step: "cloning",
          detail: repositories[1]?.url ?? null,
          repository: "web",
          operation: "creating",
          failed: false,
        },
      },
      workspace("demo", { busy: "creating", repositories }),
    );
    expect(screen.getByRole("status")).toHaveTextContent("Cloning web, 2 of 3");
  });

  it("shows no Start while the workspace is being created", () => {
    mount({}, workspace("demo", { status: "created", busy: "creating" }));
    expect(screen.queryByRole("button", { name: /Start/ })).toBeNull();
  });

  it("shows no Start, Connect or Stop while the workspace is being deleted, and says Deleting", () => {
    for (const status of ["stopped", "running"] as const) {
      mount({}, workspace("demo", { status, busy: "deleting" }));
      expect(
        screen.queryByRole("button", { name: /Start|Connect/ }),
      ).toBeNull();
      expect(screen.getByRole("article")).toHaveTextContent("Deleting");
      cleanup();
    }
  });

  it("prints the disk as used / size in one piece", () => {
    mount({}, workspace("demo", { disk_used_mib: 306, disk_size_mib: 32_768 }));
    expect(screen.getByText("306 MiB / 32 GiB")).toBeVisible();
  });

  it("tells a workspace with no volume how to get out, and keeps Start", () => {
    const calls = mount({}, workspace("demo", { status: "volume_missing" }));
    const card = screen.getByRole("article");
    expect(card).toHaveTextContent("Volume missing");
    expect(card).toHaveTextContent("Restore its volume and start it again");
    expect(card).toHaveTextContent("open Details to delete it");
    // The volume name carries the id, so it sits behind a disclosure for support.
    const disclosure = card.querySelector("details");
    expect(disclosure).toHaveTextContent("ws-w-demo");
    expect(disclosure).not.toHaveAttribute("open");
    expect(screen.getByRole("button", { name: /Start/ })).toBeEnabled();
    expect(calls.start).not.toHaveBeenCalled();
  });

  it("marks a workspace with direct SSH on as trusted, and no other", () => {
    mount({}, workspace("demo", { direct_ssh: true }));
    expect(screen.getByText("Trusted")).toBeInTheDocument();
    cleanup();
    mount({}, workspace("demo"));
    expect(screen.queryByText("Trusted")).toBeNull();
  });

  it("links the waiting count to the network tab, only when something waits", () => {
    mount({ waiting: 2 });
    expect(screen.getByRole("link", { name: "2 waiting" })).toHaveAttribute(
      "href",
      "/workspaces/w-demo/network",
    );
    cleanup();
    mount({ waiting: 0 });
    expect(screen.queryByRole("link", { name: /waiting/ })).toBeNull();
  });

  it("flags a recent out-of-memory kill", () => {
    mount({ oom: { process: "node", pid: 7, at: NOW - 120_000 } });
    expect(screen.getByRole("article")).toHaveTextContent(
      "Out of memory 2 minutes ago",
    );
  });

  it("says nothing about tools before an install ran", () => {
    mount();
    expect(screen.getByRole("article")).not.toHaveTextContent("Tools:");
  });

  it("counts the tools of a running install", () => {
    mount({
      tools: {
        phase: "installing",
        done: 1,
        total: 3,
        tools: ["node", "java"],
      },
    });
    expect(screen.getByRole("status")).toHaveTextContent(
      "Tools: installing 1 of 3 (node, java)",
    );
  });

  it("says when the tools are ready", () => {
    mount({ tools: { phase: "ready" } });
    expect(screen.getByRole("status")).toHaveTextContent("Tools: ready");
  });

  it("names the tools that failed and links the hosts it waits on to the Network tab", () => {
    mount(
      {
        tools: {
          phase: "failed",
          tools: ["node"],
          waiting_on: ["nodejs.org", "registry.npmjs.org"],
        },
      },
      workspace("demo", { id: "my site" }),
    );
    expect(screen.getByRole("status")).toHaveTextContent(
      "Tools: failed to install node",
    );
    expect(
      screen.getByRole("link", {
        name: "Waiting for you to allow nodejs.org, registry.npmjs.org",
      }),
    ).toHaveAttribute("href", "/workspaces/my%20site/network");
  });

  it("shows a failure with another cause without a waiting link", () => {
    mount({ tools: { phase: "failed", tools: ["node"], waiting_on: [] } });
    expect(screen.getByRole("status")).toHaveTextContent("failed to install");
    expect(screen.queryByRole("link", { name: /Waiting/ })).toBeNull();
  });

  it("shows progress and a failure the user can dismiss", async () => {
    const calls = mount(
      {
        progress: {
          step: "failed",
          detail: "no boot",
          operation: "starting",
          failed: true,
        },
      },
      workspace("demo", { status: "crashed" }),
    );
    expect(screen.getByRole("alert")).toHaveTextContent("no boot");
    await fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(calls.dismiss).toHaveBeenCalledWith(
      expect.objectContaining({ name: "demo" }),
    );
  });

  it("starts, and says what it is doing while busy", async () => {
    const calls = mount();
    await fireEvent.click(screen.getByRole("button", { name: "Start demo" }));
    expect(calls.start).toHaveBeenCalledOnce();
    cleanup();
    mount({}, workspace("demo", { status: "starting", busy: "starting" }));
    expect(screen.getByRole("article")).toHaveTextContent("Starting");
    expect(screen.getByRole("status")).toBeInTheDocument();
  });

  it("marks the row with the workspace's colour, and not a row without one", () => {
    mount({}, workspace("demo", { accent: "teal" }));
    const row = screen.getByRole("article");
    expect(row).toHaveClass("ws-accented");
    expect(row.getAttribute("style")).toBe(
      "--ws-accent: var(--ws-colour-teal);",
    );
    cleanup();
    mount({}, workspace("demo"));
    expect(screen.getByRole("article")).not.toHaveClass("ws-accented");
  });
});
