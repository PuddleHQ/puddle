// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FakeEnvApi, secret, variable } from "#lib/testing/fake-environment.ts";
import { FakeSource } from "#lib/testing/fake-inbox.ts";
import { EnvironmentStore } from "#lib/stores/environment.svelte.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";
import EnvironmentTable from "./EnvironmentTable.svelte";

let api: FakeEnvApi;
let store: EnvironmentStore;
const web = { kind: "workspace", id: "w-web" } as const;

beforeEach(() => {
  api = new FakeEnvApi();
  store = new EnvironmentStore(api as never, new FakeSource());
  api.global = [
    variable("EDITOR", { scope: "global", value: "vim" }),
    variable("MODE", { scope: "global", value: "global-mode" }),
  ];
  api.own["w-web"] = [
    variable("MODE", { value: "dev" }),
    secret("TOKEN", ["api.test", "cdn.test", "img.test"], {
      place: { in: "query", name: "appid" },
    }),
  ];
});
afterEach(() => {
  cleanup();
  toasts.items = [];
});

async function show(
  scope: "workspace" | "global" = "workspace",
  running = false,
) {
  await store.load(scope === "global" ? { kind: "global" } : web);
  render(EnvironmentTable, {
    store,
    label: "Environment of web-shop",
    workspace: scope === "global" ? null : "web-shop",
    running,
  });
}

const row = (name: string, scope = "workspace") =>
  document.querySelector(
    `tr[data-name="${name}"][data-scope="${scope}"]`,
  ) as HTMLElement;

describe("the environment table", () => {
  it("lists a workspace's own variables first, then the global ones it inherits", async () => {
    await show();
    const table = screen.getByRole("table", {
      name: "Environment of web-shop",
    });
    const names = within(table)
      .getAllByRole("row")
      .slice(1)
      .map(
        (r) => r.getAttribute("data-name") + "/" + r.getAttribute("data-scope"),
      );
    expect(names).toEqual([
      "MODE/workspace",
      "TOKEN/workspace",
      "EDITOR/global",
      "MODE/global",
    ]);
  });

  it("shows a plain value but never a secret's: its hosts and place instead", async () => {
    await show();
    expect(row("MODE")).toHaveTextContent("dev");
    expect(row("TOKEN")).toHaveTextContent(
      "Secret Stored in Puddle, never shown. Sent only to api.test, cdn.test and 1 more in the query parameter appid.",
    );
  });

  it("says where each row applies and marks a global one that this workspace hides", async () => {
    await show();
    expect(row("MODE")).toHaveTextContent("web-shop");
    expect(row("EDITOR", "global")).toHaveTextContent("Every workspace");
    expect(row("MODE", "global")).toHaveTextContent(
      "Hidden here by this workspace's own MODE.",
    );
    expect(row("EDITOR", "global")).not.toHaveTextContent("Hidden here");
  });

  it("offers only Override on an inherited row, and Edit and Remove on an own one", async () => {
    await show();
    expect(
      within(row("EDITOR", "global")).getByRole("button", {
        name: "Override EDITOR for web-shop",
      }),
    ).toBeInTheDocument();
    expect(within(row("EDITOR", "global")).getAllByRole("button")).toHaveLength(
      1,
    );
    expect(
      within(row("MODE")).getByRole("button", { name: "Edit MODE" }),
    ).toBeInTheDocument();
    expect(
      within(row("MODE")).getByRole("button", { name: "Remove MODE" }),
    ).toBeInTheDocument();
  });

  it("says what the global list is for when it is empty", async () => {
    api.global = [];
    await show("global");
    expect(
      screen.getByText("No variable is set for every workspace."),
    ).toBeInTheDocument();
    expect(screen.queryByRole("table")).toBeNull();
  });

  it("says a workspace with nothing has no variables of its own and none reach it", async () => {
    api.global = [];
    api.own["w-web"] = [];
    await show();
    expect(
      screen.getByText(
        "This workspace has no variables of its own, and no global ones reach it.",
      ),
    ).toBeInTheDocument();
  });

  it("says it could not read the variables", async () => {
    store.status = "failed";
    render(EnvironmentTable, { store, label: "x", workspace: null });
    expect(
      screen.getByText("Couldn't read the variables yet. Trying again."),
    ).toBeInTheDocument();
  });

  it("says it is loading", () => {
    render(EnvironmentTable, { store, label: "x", workspace: null });
    expect(screen.getByText(/Loading variables/)).toBeInTheDocument();
  });
});

describe("adding and editing", () => {
  it("adds a variable through the dialog, shows it and says Saved", async () => {
    await show("global");
    await fireEvent.click(
      screen.getByRole("button", { name: "Add variable or secret" }),
    );
    await fireEvent.input(screen.getByLabelText("Name"), {
      target: { value: "PAGER" },
    });
    await fireEvent.input(screen.getByLabelText("Value"), {
      target: { value: "less" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() =>
      expect(screen.getByRole("table")).toHaveTextContent("PAGERless"),
    );
    await waitFor(() =>
      expect(toasts.items.map((t) => t.message)).toContain("Saved PAGER."),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    // A plain variable in a global list needs no restart note.
    expect(
      screen.queryByText(/Plain variables apply at the next start/),
    ).toBeNull();
  });

  it("tells a running workspace that a plain variable applies at its next start", async () => {
    await show("workspace", true);
    await fireEvent.click(
      within(row("MODE")).getByRole("button", { name: "Edit MODE" }),
    );
    await fireEvent.input(screen.getByLabelText("Value"), {
      target: { value: "prod" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(row("MODE")).toHaveTextContent("prod"));
    expect(await screen.findByRole("status")).toHaveTextContent(
      "MODE: Plain variables apply at the next start of a running workspace",
    );
  });

  it("says a secret applies at once", async () => {
    await show("workspace", true);
    await fireEvent.click(
      within(row("TOKEN")).getByRole("button", { name: "Edit TOKEN" }),
    );
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "TOKEN: A secret's hosts and value apply at once, with no restart.",
      ),
    );
    expect(api.secretValues["TOKEN"]).toBeUndefined();
  });

  it("starts an override with the inherited name filled in", async () => {
    await show();
    await fireEvent.click(
      screen.getByRole("button", { name: "Override EDITOR for web-shop" }),
    );
    expect(screen.getByLabelText("Name")).toHaveValue("EDITOR");
    expect(screen.getByText("Applies to web-shop.")).toBeInTheDocument();
  });

  it("keeps the dialog open with the service's refusal", async () => {
    await show("global");
    await fireEvent.click(
      screen.getByRole("button", { name: "Add variable or secret" }),
    );
    await fireEvent.input(screen.getByLabelText("Name"), {
      target: { value: "PAGER" },
    });
    api.refuse = { status: 422, message: "that name is reserved" };
    await fireEvent.click(screen.getByRole("button", { name: "Add" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "That name is reserved.",
    );
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });
});

describe("removing", () => {
  it("removes a plain variable at once", async () => {
    await show();
    await fireEvent.click(
      within(row("MODE")).getByRole("button", { name: "Remove MODE" }),
    );
    await waitFor(() => expect(row("MODE")).toBeNull());
    await waitFor(() =>
      expect(toasts.items.map((t) => t.message)).toContain("Removed MODE."),
    );
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("asks before removing a secret, and Cancel keeps it", async () => {
    await show();
    await fireEvent.click(
      within(row("TOKEN")).getByRole("button", { name: "Remove TOKEN" }),
    );
    const ask = await screen.findByRole("alertdialog");
    expect(ask).toHaveTextContent("Remove TOKEN?");
    expect(ask).toHaveTextContent("It can't be shown again");
    await fireEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(row("TOKEN")).not.toBeNull();
  });

  it("removes a secret once the user confirms", async () => {
    await show();
    await fireEvent.click(
      within(row("TOKEN")).getByRole("button", { name: "Remove TOKEN" }),
    );
    await fireEvent.click(
      await screen.findByRole("button", { name: "Remove secret" }),
    );
    await waitFor(() => expect(row("TOKEN")).toBeNull());
    await waitFor(() =>
      expect(toasts.items.map((t) => t.message)).toContain("Removed TOKEN."),
    );
  });

  it("says the service could not remove it and keeps the row", async () => {
    await show();
    api.refuse = { status: 500, message: "x" };
    await fireEvent.click(
      within(row("MODE")).getByRole("button", { name: "Remove MODE" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Puddle couldn't remove the variable.",
    );
    expect(row("MODE")).not.toBeNull();
  });
});
