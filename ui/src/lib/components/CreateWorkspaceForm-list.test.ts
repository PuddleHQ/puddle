// SPDX-License-Identifier: AGPL-3.0-or-later
import { fireEvent, render, screen, within } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import {
  credential,
  ghSource,
  identity,
} from "#lib/testing/fake-identities.ts";
import { FakeRepos, repoSource, repoView } from "#lib/testing/fake-repos.ts";

import CreateWorkspaceForm from "./CreateWorkspaceForm.svelte";

const { h } = await vi.hoisted(
  () => import("./create-workspace-form-harness.ts"),
);

vi.mock("#lib/stores/repos.svelte.ts", async (original) =>
  (await import("./create-workspace-form-harness.ts")).reposMock(
    await original(),
  ),
);
vi.mock("#lib/workspaces/repo-rows.ts", async (original) =>
  (await import("./create-workspace-form-harness.ts")).repoRowsMock(
    await original(),
  ),
);
vi.mock(
  "#lib/desktop/folder-picker.ts",
  async () =>
    (await import("./create-workspace-form-harness.ts")).folderPickerMock,
);
vi.mock("$app/navigation", () => ({ goto: vi.fn() }));

import { installReset, submit, type } from "./create-workspace-form-setup.ts";

installReset();

describe("CreateWorkspaceForm list and rows", () => {
  const open = (
    prefill: { url: string; identity: number | null } | null = null,
  ) => {
    const create = vi.fn(async () => ({
      ok: true as const,
      value: workspace("web", { busy: "creating", status: "created" }),
    }));
    const work = identity(1, {
      label: "Work",
      credentials: [
        credential({ source: ghSource("w"), owners: ["acme"], rest: true }),
      ],
    });
    render(CreateWorkspaceForm, {
      props: {
        store: { create },
        identities: { identities: [work], ensureLoaded: async () => {} },
        prefill,
      },
    } as never);
    return { create };
  };

  beforeEach(() => {
    h.repos = new FakeRepos();
    h.rowLimit = undefined;
  });

  it("says nothing is listed yet, and what a search found nothing for", async () => {
    open();
    expect(await screen.findByText("No repository yet.")).toBeVisible();
    await type("Search or paste a URL", "nothing here");
    expect(
      await screen.findByText(/No match for/, {}, { timeout: 2000 }),
    ).toBeVisible();
  });

  it("never sends a typed password to the list search, nor repeats it", async () => {
    const repos = new FakeRepos();
    h.repos = repos;
    open();
    await screen.findByText("No repository yet.");
    await type("Search or paste a URL", "https://user:s3cret@github.com/x/y");
    await new Promise((done) => setTimeout(done, 400));
    expect(JSON.stringify(repos.queries)).not.toContain("s3cret");
    expect(document.body).not.toHaveTextContent("s3cret");
  });

  it("says it is reading the lists while they load", async () => {
    const repos = new FakeRepos();
    repos.hold();
    h.repos = repos;
    open();
    expect(await screen.findByText("Reading lists…")).toBeVisible();
    expect(
      await screen.findByText(
        "Still asking your Git hosts…",
        {},
        { timeout: 3000 },
      ),
    ).toBeVisible();
    repos.release();
  });

  it("marks the identity that listed the repository", async () => {
    open({ url: "https://github.com/acme/web", identity: 1 });
    const box = await screen.findByRole("combobox", {
      name: /^Git identity of /,
    });
    expect(
      within(box).getByText("Work (listed this repository)"),
    ).toBeVisible();
  });

  it("sends the user to a folder row's empty path, then to its refused origin", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await fireEvent.click(screen.getByRole("button", { name: "From folder…" }));
    await fireEvent.click(submit());
    expect(document.activeElement).toBe(
      screen.getByLabelText("Folder of the checkout"),
    );
    await fireEvent.input(screen.getByLabelText("Folder of the checkout"), {
      target: { value: "/home/you/shop" },
    });
    await fireEvent.input(
      screen.getByLabelText("Git repository (HTTPS, optional)"),
      {
        target: { value: "ftp://nope" },
      },
    );
    await fireEvent.click(submit());
    expect(document.activeElement).toBe(
      screen.getByLabelText("Git repository (HTTPS, optional)"),
    );
    expect(create).not.toHaveBeenCalled();
  });

  it("ignores other keys, and a line chosen by key at the row limit adds no row", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "a"), repoView("acme", "b")];
    repos.sources = [repoSource({ repo_count: 2 })];
    h.repos = repos;
    h.rowLimit = 1;
    open();
    await screen.findByRole("checkbox", { name: /acme\/a/ });
    const search = screen.getByLabelText("Search or paste a URL");
    await fireEvent.keyDown(search, { key: "a" });
    await fireEvent.keyDown(search, { key: "Enter" });
    expect(screen.getAllByTestId("repo-row")).toHaveLength(1);
    await fireEvent.keyDown(search, { key: "ArrowDown" });
    await fireEvent.keyDown(search, { key: "Enter" });
    expect(screen.getAllByTestId("repo-row")).toHaveLength(1);
  });

  it("unchecks a listed repository whose address cannot be read as host, owner and name", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "odd", { url: "https://github.com/acme" })];
    repos.sources = [repoSource({ repo_count: 1 })];
    h.repos = repos;
    open();
    const line = await screen.findByRole("checkbox", { name: /acme\/odd/ });
    await fireEvent.click(line);
    expect(screen.getAllByTestId("repo-row")).toHaveLength(1);
    await fireEvent.click(line);
    expect(screen.queryAllByTestId("repo-row")).toHaveLength(0);
  });

  it("walks up the list with ArrowUp and stays on the first line", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "a"), repoView("acme", "b")];
    repos.sources = [repoSource({ repo_count: 2 })];
    h.repos = repos;
    open();
    await screen.findByRole("checkbox", { name: /acme\/a/ });
    const search = screen.getByLabelText("Search or paste a URL");
    await fireEvent.keyDown(search, { key: "ArrowDown" });
    await fireEvent.keyDown(search, { key: "ArrowUp" });
    await fireEvent.keyDown(search, { key: "ArrowUp" });
    await fireEvent.keyDown(search, { key: "Enter" });
    expect(screen.getByTestId("repo-row")).toHaveTextContent("acme/a");
  });
});
