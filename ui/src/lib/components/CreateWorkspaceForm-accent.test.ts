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
const own = vi.hoisted(() => ({
  load: vi.fn(async (_id: string) => {}),
  change: vi.fn(async (_patch: unknown) => ({ ok: true })),
}));
vi.mock("#lib/stores/workspace-settings.svelte.ts", () => ({
  WorkspaceSettings: class {
    load = own.load;
    change = own.change;
  },
}));

installReset();
void h;

function mountWith(applyAccent?: (id: string, c: never) => Promise<boolean>) {
  const made = workspace("made", { busy: "creating", status: "created" });
  const create = vi.fn(async () => ({ ok: true as const, value: made }));
  const onCreated = vi.fn();
  render(CreateWorkspaceForm, {
    props: {
      store: { create },
      onCreated,
      settings: settings(),
      ...(applyAccent ? { applyAccent } : {}),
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

  it("by default goes through the new workspace's own settings", async () => {
    own.load.mockClear();
    own.change.mockClear();
    const { made, onCreated } = mountWith();
    await fill();
    await fireEvent.click(screen.getByRole("radio", { name: "Pink" }));
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(onCreated).toHaveBeenCalled());
    expect(own.load).toHaveBeenCalledWith(made.id);
    expect(own.change).toHaveBeenCalledWith({ accent: "pink" });
  });
});
