// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { WorkspaceSettings } from "#lib/stores/workspace-settings.svelte.ts";
import { clearDraft } from "#lib/workspaces/draft.ts";
import Page from "./+page.svelte";

const h = vi.hoisted(() => ({
  goto: vi.fn(),
  search: "",
}));
vi.mock("$app/navigation", () => ({ goto: h.goto }));
vi.mock("$app/state", () => ({
  page: {
    get url() {
      return new URL(`http://localhost/workspaces/new${h.search}`);
    },
  },
}));

afterEach(() => {
  cleanup();
  clearDraft();
  h.goto.mockReset();
  h.search = "";
  workspaces.list = [];
  workspaces.status = "loading";
  vi.restoreAllMocks();
});

describe("the New workspace screen", () => {
  it("folds the resources under Options, with no submenu", async () => {
    render(Page);
    const memory = await screen.findByLabelText("Memory (GiB)");
    expect(memory).not.toBeVisible();
    await fireEvent.click(screen.getByText(/^Options/));
    expect(memory).toBeVisible();
    expect(screen.getByLabelText("Image")).toBeVisible();
    expect(
      screen.queryByText(/Start folder, image, memory and CPUs/),
    ).toBeNull();
  });

  it("opens with no repository row from ?empty=1", async () => {
    h.search = "?empty=1";
    render(Page);
    expect(await screen.findByLabelText("Name")).toBeVisible();
    expect(screen.queryAllByTestId("repo-row")).toHaveLength(0);
  });

  it("takes the repository from the link", async () => {
    h.search = "?url=https%3A%2F%2Fgithub.com%2Facme%2Fweb";
    render(Page);
    expect(await screen.findByTestId("repo-row")).toHaveTextContent("acme/web");
  });

  it("goes back to the list on Cancel", async () => {
    render(Page);
    await fireEvent.click(
      await screen.findByRole("button", { name: "Cancel" }),
    );
    expect(h.goto).toHaveBeenCalledWith("/workspaces");
  });

  it("goes to the list once a workspace was accepted", async () => {
    vi.spyOn(workspaces, "create").mockResolvedValue({
      ok: true,
      value: workspace("web"),
    });
    render(Page);
    const search = await screen.findByLabelText("Search or paste a URL");
    await fireEvent.input(search, {
      target: { value: "https://github.com/acme/web" },
    });
    await fireEvent.keyDown(search, { key: "Enter" });
    await fireEvent.click(
      await screen.findByRole("button", { name: "Create workspace" }),
    );
    await vi.waitFor(() => expect(h.goto).toHaveBeenCalledWith("/workspaces"));
  });

  it("opens the new workspace when the repository came from a link", async () => {
    vi.spyOn(workspaces, "create").mockResolvedValue({
      ok: true,
      value: workspace("web"),
    });
    h.search = "?url=https%3A%2F%2Fgithub.com%2Facme%2Fweb";
    render(Page);
    await fireEvent.click(
      await screen.findByRole("button", { name: "Create workspace" }),
    );
    await vi.waitFor(() =>
      expect(h.goto).toHaveBeenCalledWith("/workspaces/w-web"),
    );
  });
});

describe("New workspace like this", () => {
  const original = workspace("api", {
    repositories: [
      {
        entry: "e1",
        url: "https://github.com/acme/api.git",
        directory: "api",
        branch: null,
      },
      {
        entry: "e2",
        url: "https://github.com/acme/docs.git",
        directory: "handbook",
        branch: null,
      },
    ],
    image: "ghcr.io/acme/dev:1",
    memory_mib: 6144,
    start_folder: "api/src",
    accent: "orange",
  });

  function ownCpus(cpus: number | null, status: "ready" | "failed" = "ready") {
    vi.spyOn(WorkspaceSettings.prototype, "load").mockImplementation(
      async function (this: WorkspaceSettings) {
        this.status = status;
        this.overrides = status === "ready" ? ({ cpus } as never) : null;
      },
    );
  }

  it("fills the form from the workspace and leaves the rest out", async () => {
    ownCpus(3);
    workspaces.list = [original, workspace("api 2")];
    workspaces.status = "ready";
    h.search = "?like=w-api";
    render(Page);
    expect(await screen.findByLabelText("Name")).toHaveValue("api 3");
    const lines = screen.getAllByTestId("repo-row");
    expect(lines).toHaveLength(2);
    expect(lines[0]).toHaveTextContent("acme/api");
    expect(screen.getByLabelText("Directory of acme/docs")).toHaveValue(
      "handbook",
    );
    expect(screen.getByLabelText("Image")).toHaveValue("ghcr.io/acme/dev:1");
    expect(screen.getByLabelText("Memory (GiB)")).toHaveValue("6");
    expect(screen.getByLabelText("Start folder")).toHaveValue("api/src");
    expect(document.getElementById("new-ws-cpus-unread")).toBeNull();
  });

  it("creates with the copied repositories and opens the new workspace", async () => {
    ownCpus(3);
    const create = vi.spyOn(workspaces, "create").mockResolvedValue({
      ok: true,
      value: workspace("api 2"),
    });
    workspaces.list = [original];
    workspaces.status = "ready";
    h.search = "?like=w-api";
    render(Page);
    await screen.findByLabelText("Name");
    await fireEvent.click(
      await screen.findByRole("button", { name: "Create workspace" }),
    );
    await vi.waitFor(() => expect(create).toHaveBeenCalledTimes(1));
    expect(create).toHaveBeenCalledWith({
      name: "api 2",
      image: "ghcr.io/acme/dev:1",
      memory_mib: 6144,
      start_folder: "api/src",
      repositories: [
        { url: "https://github.com/acme/api.git" },
        { url: "https://github.com/acme/docs.git", directory: "handbook" },
      ],
    });
    await vi.waitFor(() =>
      expect(h.goto).toHaveBeenCalledWith("/workspaces/w-api%202"),
    );
  });

  it("says so when the workspace's own CPU count could not be read", async () => {
    ownCpus(null, "failed");
    workspaces.list = [original];
    workspaces.status = "ready";
    h.search = "?like=w-api";
    render(Page);
    await screen.findByLabelText("Name");
    expect(document.getElementById("new-ws-cpus-unread")).toHaveTextContent(
      "Puddle could not read that workspace's CPU count, so the new one follows the default.",
    );
    expect(screen.getByLabelText("Name")).toHaveValue("api 2");
  });

  it("says there is nothing to copy when the workspace is gone", async () => {
    workspaces.list = [];
    workspaces.status = "ready";
    h.search = "?like=w-gone";
    render(Page);
    expect(
      await screen.findByRole("heading", { name: "No such workspace" }),
    ).toBeVisible();
    expect(screen.queryByLabelText("Name")).toBeNull();
  });

  it("says so when the workspaces could not be read", async () => {
    workspaces.list = [];
    workspaces.status = "failed";
    workspaces.loadError = "The service is not answering.";
    h.search = "?like=w-api";
    render(Page);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Puddle can't read the workspaces to copy one: The service is not answering.",
    );
    workspaces.loadError = null;
  });
});
