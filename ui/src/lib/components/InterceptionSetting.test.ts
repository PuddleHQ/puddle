// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = await vi.hoisted(async () => {
  const mod = await import("#lib/testing/fake-learned.ts");
  return new mod.FakeLearnedApi();
});
vi.mock("#lib/api/client.ts", () => ({ api }));

import { learned } from "#lib/testing/fake-learned.ts";
import InterceptionSetting from "./InterceptionSetting.svelte";

beforeEach(() => {
  api.hosts = [];
  api.view = {
    workspace: "w-web" as never,
    mode: "inherit",
    effective_mode: "known_only",
    never_decrypt: [],
    global_never_decrypt: [],
  };
  api.calls = [];
  api.bodies = [];
  api.down = false;
  api.refuse = null;
});
afterEach(cleanup);

const select = () =>
  screen.findByRole("combobox", {
    name: "Which hosts to decrypt",
  }) as Promise<HTMLSelectElement>;

describe("a workspace's interception setting", () => {
  it("shows the mode in force and says it is the global setting", async () => {
    render(InterceptionSetting, { id: "w-web" });
    expect(await select()).toHaveValue("known_only");
    expect(screen.getByText("Global setting")).toBeInTheDocument();
    expect(
      document.getElementById("ws-interception-mode-desc"),
    ).toHaveTextContent(
      "On other hosts a rule can only allow or deny the whole host.",
    );
    expect(
      screen.queryByRole("button", { name: /Use the global setting/ }),
    ).toBeNull();
  });

  it("saves a chosen mode, says so and offers to go back to the global one", async () => {
    render(InterceptionSetting, { id: "w-web" });
    await fireEvent.change(await select(), { target: { value: "all" } });
    expect(
      await screen.findByText("Interception mode saved."),
    ).toBeInTheDocument();
    expect(screen.getByText("This workspace")).toBeInTheDocument();
    expect(screen.getByText(/Applies at once/)).toBeInTheDocument();
    expect(
      document.getElementById("ws-interception-mode-desc"),
    ).not.toHaveTextContent(
      "On other hosts a rule can only allow or deny the whole host.",
    );
    expect(api.bodies[0]).toEqual({ mode: "all" });
  });

  it("goes back to the global setting from Use global", async () => {
    api.view.mode = "all";
    api.view.effective_mode = "all";
    render(InterceptionSetting, { id: "w-web" });
    await select();
    await fireEvent.click(
      screen.getByRole("button", { name: /Use the global setting again/ }),
    );
    await waitFor(() =>
      expect(screen.getByText("Global setting")).toBeInTheDocument(),
    );
    expect(api.bodies[0]).toEqual({ mode: "inherit" });
    expect(await select()).toHaveValue("known_only");
  });

  it("puts the select back and says why when the mode is refused", async () => {
    render(InterceptionSetting, { id: "w-web" });
    const box = await select();
    api.refuse = "Mode refused";
    await fireEvent.change(box, { target: { value: "all" } });
    expect(await screen.findByRole("alert")).toHaveTextContent("Mode refused");
    await waitFor(() => expect(box).toHaveValue("known_only"));
    expect(screen.queryByText("Interception mode saved.")).toBeNull();
  });

  it("saves the never-decrypt names of this workspace", async () => {
    render(InterceptionSetting, { id: "w-web" });
    await select();
    const names = screen.getByRole("textbox", {
      name: "Never decrypt in this workspace",
    });
    await fireEvent.input(names, { target: { value: "bank.example" } });
    await fireEvent.click(screen.getByRole("button", { name: /Save/ }));
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
    expect(api.view.never_decrypt).toEqual(["bank.example"]);
  });

  it("lists the names no workspace decrypts, with a link to the global settings", async () => {
    api.view.global_never_decrypt = ["a.test", "b.test"];
    render(InterceptionSetting, { id: "w-web" });
    await select();
    expect(screen.getByText(/a\.test, b\.test/)).toBeInTheDocument();
    expect(
      screen.getByRole("link", { name: "global settings" }),
    ).toHaveAttribute("href", "/settings/network#set-interception-mode");
  });

  it("shows no global line when no name is global", async () => {
    render(InterceptionSetting, { id: "w-web" });
    await select();
    expect(screen.queryByRole("link", { name: "global settings" })).toBeNull();
  });

  it("shows the learned hosts of the workspace under the setting", async () => {
    api.hosts = [learned("java.test")];
    render(InterceptionSetting, { id: "w-web" });
    expect(await screen.findByText("java.test")).toBeInTheDocument();
  });

  it("says why the setting could not be read, and shows no controls", async () => {
    api.down = true;
    render(InterceptionSetting, { id: "w-web" });
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Couldn't read this setting.",
    );
    expect(screen.queryByRole("combobox")).toBeNull();
  });
});
