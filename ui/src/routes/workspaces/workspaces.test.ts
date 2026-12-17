// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = await vi.hoisted(async () => {
  const inbox = await import("#lib/testing/fake-inbox.ts");
  const ws = await import("#lib/testing/fake-workspaces.ts");
  const settings = await import("#lib/testing/fake-settings.ts");
  return {
    settings: new settings.FakeSettings(),
    inbox: new inbox.FakeInbox(),
    source: new inbox.FakeSource(),
    request: inbox.request,
    api: new ws.FakeWorkspaces(),
    workspace: ws.workspace,
  };
});

const goto = vi.hoisted(() => vi.fn());
vi.mock("$app/navigation", () => ({ goto }));
vi.mock("#lib/stores/pending.svelte.ts", async (original) => {
  const mod = await original<typeof import("#lib/stores/pending.svelte.ts")>();
  return {
    ...mod,
    pending: new mod.PendingStore({
      api: h.inbox as never,
      source: h.source,
      pollMs: 60_000,
    }),
  };
});
vi.mock("#lib/stores/global-settings.svelte.ts", async (original) => {
  const mod =
    await original<typeof import("#lib/stores/global-settings.svelte.ts")>();
  return {
    ...mod,
    globalSettings: new mod.GlobalSettings(h.settings as never),
  };
});
vi.mock("#lib/stores/workspaces.svelte.ts", async (original) => {
  const mod =
    await original<typeof import("#lib/stores/workspaces.svelte.ts")>();
  return {
    ...mod,
    workspaces: new mod.WorkspaceStore({
      api: h.api as never,
      source: h.source,
      pollMs: 60_000,
    }),
  };
});

import { pending } from "#lib/stores/pending.svelte.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";
import { workspaceActions } from "#lib/stores/workspace-actions.svelte.ts";
import { globalSettings } from "#lib/stores/global-settings.svelte.ts";
import { workspaceSort } from "#lib/stores/workspace-sort.svelte.ts";
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import Layout from "./+layout.svelte";
import ListPage from "./+page.svelte";

const { inbox, source, api, workspace, request, settings } = h;

function reset() {
  inbox.open = [];
  inbox.calls = [];
  inbox.down = false;
  api.list = [];
  api.calls = [];
  api.bodies = [];
  api.down = false;
  api.refuse.clear();
  pending.rows = [];
  pending.status = "loading";
  workspaces.list = [];
  workspaces.status = "loading";
  workspaces.progress = {};
  workspaces.oom = {};
  settings.reset();
  globalSettings.view = null;
  workspaceSort.order = "name";
  localStorage.clear();
  goto.mockClear();
  workspaceActions.connectOpen = false;
  workspaceActions.renameOpen = false;
  workspaceActions.renaming = null;
  workspaceActions.trustOpen = false;
  for (const t of [...toasts.items]) toasts.dismiss(t.id);
}

beforeEach(reset);
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

async function mount() {
  const view = render(ListPage);
  await workspaces.refresh();
  await pending.refresh();
  return view;
}

describe("the workspace list", () => {
  it("shows a loading line, then a row per workspace with a count", async () => {
    api.list = [
      workspace("web-shop", { status: "running" }),
      workspace("docs"),
    ];
    render(ListPage);
    expect(screen.getByText(/Loading workspaces/)).toBeInTheDocument();
    await workspaces.refresh();
    expect(
      await screen.findByRole("heading", { level: 1, name: "Workspaces" }),
    ).toBeInTheDocument();
    expect(screen.getAllByRole("article")).toHaveLength(2);
    expect(screen.getByText("2 workspaces, 1 running")).toBeInTheDocument();
    expect(
      screen.getByRole("list", { name: "Workspaces" }),
    ).toBeInTheDocument();
  });

  it("says one workspace in the singular", async () => {
    api.list = [workspace("only")];
    await mount();
    expect(
      await screen.findByText("1 workspace, 0 running"),
    ).toBeInTheDocument();
  });

  it("says so when the service didn't answer", async () => {
    api.down = true;
    await mount();
    expect(
      await screen.findByText(
        /Couldn't read the workspaces\. Puddle's service isn't answering\./,
      ),
    ).toBeInTheDocument();
  });

  it("keeps the list but says it may be out of date when a refresh fails", async () => {
    api.list = [workspace("a-shop")];
    await mount();
    await screen.findByText("1 workspace, 0 running");
    api.down = true;
    await workspaces.refresh();
    expect(
      await screen.findByText(/Couldn't refresh the workspaces/),
    ).toBeInTheDocument();
    expect(screen.getByText("1 workspace, 0 running")).toBeInTheDocument();
  });

  it("shows the whole create form when there is none, not a short one or a box about it", async () => {
    await mount();
    expect(
      await screen.findByRole("region", { name: "New workspace" }),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("Name")).toBeVisible();
    expect(screen.getByLabelText("Image")).toBeInTheDocument();
    expect(screen.getByLabelText("Memory (GiB)")).toBeInTheDocument();
    expect(screen.queryByText("No workspaces yet")).toBeNull();
    expect(screen.queryByRole("button", { name: "More options" })).toBeNull();
    expect(screen.queryByRole("button", { name: "New workspace" })).toBeNull();
    expect(screen.getAllByRole("heading", { level: 1 })).toHaveLength(1);
  });

  it("opens the New workspace screen from the header button", async () => {
    api.list = [workspace("a")];
    await mount();
    await fireEvent.click(
      await screen.findByRole("button", { name: "New workspace" }),
    );
    expect(goto).toHaveBeenCalledWith("/workspaces/new");
  });

  it("creates scratch-N from the Scratch button and opens it", async () => {
    api.list = [workspace("scratch-1")];
    await mount();
    await fireEvent.click(
      await screen.findByRole("button", { name: "Scratch" }),
    );
    await vi.waitFor(() => expect(goto).toHaveBeenCalled());
    expect(api.bodies.at(-1)).toMatchObject({
      name: "scratch-2",
      repositories: [],
    });
    expect(goto.mock.calls.at(-1)![0]).toMatch(/^\/workspaces\/.+/);
  });

  it("offers Scratch on the empty list too", async () => {
    await mount();
    expect(
      await screen.findByRole("button", { name: "Scratch" }),
    ).toBeVisible();
  });

  it("starts a workspace from its row", async () => {
    api.list = [workspace("docs")];
    await mount();
    await fireEvent.click(
      await screen.findByRole("button", { name: "Start docs" }),
    );
    await vi.waitFor(() =>
      expect(workspaces.byId("w-docs")?.busy).toBe("starting"),
    );
    expect(screen.getByRole("article")).toHaveTextContent("Starting");
  });

  it("asks to rename or delete a workspace from its row menu", async () => {
    const ask = vi
      .spyOn(workspaceActions, "askDelete")
      .mockResolvedValue(undefined);
    api.list = [workspace("docs")];
    await mount();
    const choose = async (item: string) => {
      await fireEvent.keyDown(
        await screen.findByRole("button", { name: "More about docs" }),
        { key: "Enter" },
      );
      await fireEvent.click(
        await screen.findByRole("menuitem", { name: item }),
      );
    };
    await choose("Rename docs");
    expect(workspaceActions.renameOpen).toBe(true);
    expect(workspaceActions.renaming?.id).toBe("w-docs");
    await choose("Delete docs");
    expect(ask).toHaveBeenCalledWith(expect.objectContaining({ id: "w-docs" }));
    ask.mockRestore();
  });

  it("opens the New workspace screen filled from a workspace's row menu", async () => {
    api.list = [workspace("docs")];
    await mount();
    await fireEvent.keyDown(
      await screen.findByRole("button", { name: "More about docs" }),
      { key: "Enter" },
    );
    await fireEvent.click(
      await screen.findByRole("menuitem", { name: "New workspace like this" }),
    );
    expect(goto).toHaveBeenCalledWith("/workspaces/new?like=w-docs");
  });

  it("connects to and stops a running workspace from its row", async () => {
    api.list = [workspace("docs", { status: "running" })];
    await mount();
    await fireEvent.click(
      await screen.findByRole("button", { name: "Connect to docs" }),
    );
    expect(workspaceActions.connectOpen).toBe(true);
    expect(workspaceActions.connectFor?.id).toBe("w-docs");
    await fireEvent.keyDown(
      screen.getByRole("button", { name: "More about docs" }),
      { key: "Enter" },
    );
    await fireEvent.click(
      await screen.findByRole("menuitem", { name: "Stop docs" }),
    );
    await vi.waitFor(() =>
      expect(workspaces.byId("w-docs")?.busy).toBe("stopping"),
    );
  });

  it("shows each row's own waiting count and no banner above the list", async () => {
    api.list = [workspace("a"), workspace("b")];
    inbox.add(request(1, { workspace: "w-a" as never }), "example.com");
    inbox.add(request(2, { workspace: "w-b" as never }), "example.com");
    inbox.add(request(3, { workspace: "w-b" as never }), "example.org");
    await mount();
    expect(
      await screen.findByRole("link", { name: "1 waiting" }),
    ).toHaveAttribute("href", "/workspaces/w-a/network");
    expect(screen.getByRole("link", { name: "2 waiting" })).toHaveAttribute(
      "href",
      "/workspaces/w-b/network",
    );
    expect(screen.queryByText(/requests waiting/)).toBeNull();
  });

  it("shows the out-of-memory flag and a failure with a Dismiss", async () => {
    api.list = [workspace("a", { status: "running" })];
    await mount();
    workspaces.handleEvent({
      type: "oom_kill",
      workspace: "w-a",
      pid: 3,
      process: "node",
    });
    expect(await screen.findByText(/Out of memory/)).toBeInTheDocument();
    workspaces.handleEvent({
      type: "workspace_progress",
      workspace: "w-a",
      step: "failed",
      detail: "boom",
    });
    await fireEvent.click(
      await screen.findByRole("button", { name: "Dismiss" }),
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("ticks the out-of-memory age every 30 seconds", async () => {
    const start = Date.now();
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
    vi.setSystemTime(start);
    api.list = [workspace("a", { status: "running" })];
    await mount();
    workspaces.handleEvent({
      type: "oom_kill",
      workspace: "w-a",
      pid: 3,
      process: "node",
    });
    expect(
      await screen.findByText(/Out of memory just now/),
    ).toBeInTheDocument();
    vi.setSystemTime(start + 2 * 60_000);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(screen.getByText(/Out of memory 2 minutes ago/)).toBeInTheDocument();
  });
});

describe("the workspace list filter and sort", () => {
  const rows = () =>
    screen
      .getAllByRole("heading", { level: 2 })
      .map((h) => h.textContent?.trim());

  beforeEach(() => {
    localStorage.clear();
    api.list = [
      workspace("delta", { status: "stopped", created_at: 30 }),
      workspace("alpha", { status: "running", created_at: 10 }),
      workspace("charlie", { status: "running", created_at: 40 }),
      workspace("bravo", { status: "crashed", created_at: 20 }),
    ];
  });

  it("lists by name at first", async () => {
    await mount();
    await screen.findByText("4 workspaces, 2 running");
    expect(rows()).toEqual(["alpha", "bravo", "charlie", "delta"]);
  });

  it("filters by name and by repository, and Clear brings the rows back", async () => {
    await mount();
    const box = await screen.findByRole("searchbox", {
      name: "Filter workspaces",
    });
    await fireEvent.input(box, { target: { value: "acme/br" } });
    expect(rows()).toEqual(["bravo"]);
    await fireEvent.input(box, { target: { value: "zzz" } });
    expect(screen.queryAllByRole("article")).toHaveLength(0);
    expect(screen.getByText(/No workspace matches/)).toHaveTextContent(
      "No workspace matches \u201czzz\u201d.",
    );
    await fireEvent.click(screen.getByRole("button", { name: "Clear filter" }));
    expect(rows()).toEqual(["alpha", "bravo", "charlie", "delta"]);
    expect(box).toHaveValue("");
  });

  it("sorts running first and newest first, and keeps the choice in the settings", async () => {
    await mount();
    const menu = await screen.findByRole("combobox", { name: "Sort" });
    await fireEvent.change(menu, { target: { value: "status" } });
    expect(rows()).toEqual(["alpha", "charlie", "bravo", "delta"]);
    await vi.waitFor(() => expect(settings.ui.workspace_sort).toBe("status"));
    expect(localStorage.getItem("puddle.workspaces.sort")).toBeNull();
    await fireEvent.change(menu, { target: { value: "created" } });
    expect(rows()).toEqual(["charlie", "delta", "bravo", "alpha"]);
    await vi.waitFor(() => expect(settings.ui.workspace_sort).toBe("created"));
  });

  it("starts on the order in the settings", async () => {
    settings.ui.workspace_sort = "created";
    await mount();
    await screen.findByText("4 workspaces, 2 running");
    await vi.waitFor(() =>
      expect(rows()).toEqual(["charlie", "delta", "bravo", "alpha"]),
    );
    expect(screen.getByRole("combobox", { name: "Sort" })).toHaveValue(
      "created",
    );
  });

  it("carries an order kept in the browser into the settings once", async () => {
    localStorage.setItem("puddle.workspaces.sort", "created");
    await mount();
    await screen.findByText("4 workspaces, 2 running");
    await vi.waitFor(() => expect(settings.ui.workspace_sort).toBe("created"));
    expect(rows()).toEqual(["charlie", "delta", "bravo", "alpha"]);
    await vi.waitFor(() =>
      expect(localStorage.getItem("puddle.workspaces.sort")).toBeNull(),
    );
  });

  it("focuses the filter on the slash key, but not while typing, with a dialog open or with a modifier", async () => {
    await mount();
    const box = await screen.findByRole("searchbox", {
      name: "Filter workspaces",
    });
    const press = (target: Element | Window, init: KeyboardEventInit = {}) => {
      const event = new KeyboardEvent("keydown", {
        key: "/",
        bubbles: true,
        cancelable: true,
        ...init,
      });
      target.dispatchEvent(event);
      return event;
    };
    expect(press(document.body, { ctrlKey: true }).defaultPrevented).toBe(
      false,
    );
    expect(press(document.body, { key: "a" }).defaultPrevented).toBe(false);
    expect(box).not.toHaveFocus();
    const select = screen.getByRole("combobox", { name: "Sort" });
    expect(press(select).defaultPrevented).toBe(false);
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    document.body.append(dialog);
    expect(press(document.body).defaultPrevented).toBe(false);
    dialog.remove();
    expect(box).not.toHaveFocus();
    expect(press(document.body).defaultPrevented).toBe(true);
    expect(box).toHaveFocus();
  });

  it("offers no filter on the empty list", async () => {
    api.list = [];
    await mount();
    await screen.findByRole("region", { name: "New workspace" });
    expect(
      screen.queryByRole("searchbox", { name: "Filter workspaces" }),
    ).toBeNull();
    const event = new KeyboardEvent("keydown", {
      key: "/",
      cancelable: true,
      bubbles: true,
    });
    document.body.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(false);
  });
});

describe("the workspaces layout", () => {
  it("listens for the waiting requests of the section, shows the dialogs and toasts, and stops on leaving", async () => {
    api.list = [workspace("a", { status: "running" })];
    const start = vi.spyOn(workspaces, "start");
    const startPending = vi.spyOn(pending, "start");
    const view = render(Layout, { children: (() => {}) as never });
    // The shell reads the list (the sidebar counts it); this section adds the waiting requests.
    expect(start).not.toHaveBeenCalled();
    const stopList = workspaces.start();
    expect(startPending).toHaveBeenCalledOnce();
    expect(workspaces.onSettled).toBe(workspaceActions.settled);
    expect(
      screen.getByRole("region", { name: "Notifications" }),
    ).toBeInTheDocument();
    // The end of an operation reaches the user as a toast.
    await workspaces.refresh();
    source.emit({
      type: "workspace_progress",
      workspace: "w-a",
      step: "stopping",
      detail: null,
    });
    source.emit({
      type: "workspace_progress",
      workspace: "w-a",
      step: "done",
      detail: null,
    });
    await vi.waitFor(() =>
      expect(toasts.items.at(-1)?.message).toBe("Stopped a."),
    );
    view.unmount();
    stopList();
    expect(workspaces.onSettled).toBeNull();
    start.mockRestore();
    startPending.mockRestore();
  });
});
