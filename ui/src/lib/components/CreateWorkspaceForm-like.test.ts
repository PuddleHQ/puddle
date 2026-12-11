// SPDX-License-Identifier: AGPL-3.0-or-later
import { fireEvent, render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import { draftFromWorkspace, saveDraft } from "#lib/workspaces/draft.ts";
import { newRow } from "#lib/workspaces/repo-rows.ts";
import CreateWorkspaceForm from "./CreateWorkspaceForm.svelte";
import {
  installReset,
  settings,
  submit,
} from "./create-workspace-form-setup.ts";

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

installReset();
void h;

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

function mountLike(cpus: number | null) {
  const made = workspace("api 2", { busy: "creating", status: "created" });
  const create = vi.fn(async (_body: unknown) => ({
    ok: true as const,
    value: made,
  }));
  const applyAccent = vi.fn(async () => true);
  render(CreateWorkspaceForm, {
    props: {
      store: { create, list: [original] },
      settings: settings({ max_cpus: 8, host_cpus: 16 }),
      like: draftFromWorkspace(original, [original], cpus),
      applyAccent,
    },
  } as never);
  return { create, applyAccent, made };
}

describe("the form opened like an existing workspace", () => {
  it("sends the copied repositories, settings and colour as a new workspace", async () => {
    const { create, applyAccent, made } = mountLike(3);
    await screen.findByRole("region");
    expect(screen.getByLabelText("Name")).toHaveValue("api 2");
    expect(screen.getByLabelText("CPUs")).toHaveValue("3");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create).toHaveBeenCalledWith({
      name: "api 2",
      repositories: [
        { url: "https://github.com/acme/api.git" },
        { url: "https://github.com/acme/docs.git", directory: "handbook" },
      ],
      start_folder: "api/src",
      image: "ghcr.io/acme/dev:1",
      memory_mib: 6144,
      cpus: 3,
    });
    await vi.waitFor(() =>
      expect(applyAccent).toHaveBeenCalledWith(made.id, "orange"),
    );
  });

  it("follows the default CPU count when the original had none of its own", async () => {
    const { create } = mountLike(null);
    await screen.findByRole("region");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toMatchObject({ cpus: 4 });
  });

  it("says when it replaced an unsent draft", async () => {
    saveDraft({
      rows: [newRow(1, "https://github.com/acme/other.git")],
      name: "other",
      nameTouched: true,
      image: "",
      memoryGib: "",
      cpusChosen: null,
      startFolder: "",
    });
    mountLike(null);
    await screen.findByRole("region");
    expect(document.getElementById("new-ws-replaced")).toHaveTextContent(
      "This copy replaced the draft you had not sent.",
    );
    expect(screen.getByLabelText("Name")).toHaveValue("api 2");
  });
});
