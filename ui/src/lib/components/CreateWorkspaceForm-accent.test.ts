// SPDX-License-Identifier: AGPL-3.0-or-later
import { fireEvent, render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";
import CreateWorkspaceForm from "./CreateWorkspaceForm.svelte";
import {
  installReset,
  settings,
  submit,
  type,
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

function mountWith(applyAccent: (id: string, c: never) => Promise<boolean>) {
  const made = workspace("made", { busy: "creating", status: "created" });
  const create = vi.fn(async () => ({ ok: true as const, value: made }));
  const onCreated = vi.fn();
  render(CreateWorkspaceForm, {
    props: {
      store: { create },
      onCreated,
      settings: settings(),
      applyAccent,
    },
  } as never);
  return { create, onCreated, made };
}

async function fill() {
  await screen.findByRole("region");
  await type("Git repository (HTTPS)", "https://github.com/acme/shop.git");
  await type("Name", "shop");
}

describe("the colour of a new workspace", () => {
  it("is saved on the new workspace after it is created", async () => {
    const apply = vi.fn(async () => true);
    const { made, onCreated } = mountWith(apply);
    await fill();
    await fireEvent.click(screen.getByRole("radio", { name: "Teal" }));
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(onCreated).toHaveBeenCalled());
    expect(apply).toHaveBeenCalledWith(made.id, "teal");
  });

  it("is not saved when none is chosen", async () => {
    const apply = vi.fn(async () => true);
    const { onCreated } = mountWith(apply);
    await fill();
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(onCreated).toHaveBeenCalled());
    expect(apply).not.toHaveBeenCalled();
  });

  it("says so when the workspace was made but the colour was not kept", async () => {
    const { onCreated } = mountWith(async () => false);
    await fill();
    await fireEvent.click(screen.getByRole("radio", { name: "Red" }));
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(onCreated).toHaveBeenCalled());
    expect(toasts.items.map((t) => t.message).join(" ")).toContain(
      "its colour was not saved",
    );
  });
});
