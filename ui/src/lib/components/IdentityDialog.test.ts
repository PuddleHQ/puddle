// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { describeSource } from "#lib/identities/model.ts";
import { IdentitiesStore } from "#lib/stores/identities.svelte.ts";
import {
  credential,
  FakeIdentities,
  ghSource,
  identity,
  profile,
} from "#lib/testing/fake-identities.ts";
import IdentityDialog from "./IdentityDialog.svelte";

let api: FakeIdentities;
let store: IdentitiesStore;
let onSaved: ReturnType<typeof vi.fn>;

beforeEach(async () => {
  api = new FakeIdentities();
  api.found = {
    accounts: [
      {
        via: "gh",
        host: "github.com",
        account: "tijs-work",
        org: null,
        signed_in: true,
      },
    ],
    problems: [],
  };
  store = new IdentitiesStore({ api: api as never });
  onSaved = vi.fn();
});
afterEach(cleanup);

function mount(props: {
  mode: "create" | "edit";
  identity?: never;
  open?: boolean;
}) {
  return render(IdentityDialog, {
    open: true,
    store,
    onSaved,
    ...props,
  } as never);
}

const type = (label: string | RegExp, value: string) =>
  fireEvent.input(screen.getByLabelText(label), { target: { value } });
const dialog = () => screen.getByRole("dialog");

describe("adding an identity", () => {
  it("makes one with an author and a credential found on this computer", async () => {
    mount({ mode: "create" });
    expect(dialog()).toHaveTextContent("Add identity");
    await type("Identity name", "Work");
    await fireEvent.input(screen.getByLabelText("Author name"), {
      target: { value: "Tijs Work" },
    });
    await fireEvent.input(screen.getByLabelText("Author email"), {
      target: { value: "tijs@acme.example" },
    });
    await fireEvent.click(
      screen.getByRole("button", { name: "Add a credential" }),
    );
    await fireEvent.click(
      await screen.findByLabelText(/tijs-work on github.com/),
    );
    await fireEvent.click(
      screen.getByRole("button", { name: "Add credential" }),
    );
    expect(
      await screen.findByText(
        "gh · tijs-work · github.com: the rest of github.com",
      ),
    ).toBeInTheDocument();
    await fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(onSaved.mock.calls[0]![0]).toMatchObject({
      label: "Work",
      author: { name: "Tijs Work", email: "tijs@acme.example" },
    });
    expect(store.identities).toHaveLength(1);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("flags a duplicate name and a bad email while typing, not only at Save", async () => {
    api.identities = [identity(1, { label: "Work" })];
    await store.refresh();
    mount({ mode: "create" });
    expect(screen.queryByRole("alert")).toBeNull();
    await type("Identity name", "work");
    expect(screen.getByRole("alert")).toHaveTextContent("already called work");
    await type("Identity name", "Home");
    expect(screen.queryByRole("alert")).toBeNull();
    await type("Author name", "Ada");
    await type("Author email", "ada");
    expect(screen.getByRole("alert")).toHaveTextContent("needs an @");
  });

  it("checks the name and the author first and puts focus on the first problem", async () => {
    api.identities = [identity(1, { label: "Work" })];
    await store.refresh();
    mount({ mode: "create" });
    const save = () =>
      fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    await save();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Give the identity a name",
    );
    expect(screen.getByLabelText("Identity name")).toHaveFocus();
    await type("Identity name", "work");
    await save();
    expect(screen.getByRole("alert")).toHaveTextContent("already called work");
    await type("Identity name", "Home");
    await save();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Enter the name Git writes",
    );
    await fireEvent.input(screen.getByLabelText("Author name"), {
      target: { value: "A" },
    });
    await save();
    expect(screen.getByRole("alert")).toHaveTextContent("Enter the email");
    expect(api.calls).not.toContain("POST /api/identities");
  });

  it("shows the host's refusal and stays open", async () => {
    mount({ mode: "create" });
    await type("Identity name", "Home");
    await fireEvent.input(screen.getByLabelText("Author name"), {
      target: { value: "A" },
    });
    await fireEvent.input(screen.getByLabelText("Author email"), {
      target: { value: "a@b.example" },
    });
    api.refuse = { status: 409, message: "the label is taken" };
    await fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "The label is taken.",
    );
    expect(onSaved).not.toHaveBeenCalled();
    expect(dialog()).toBeInTheDocument();
  });

  it("closes the credential editor without adding anything", async () => {
    mount({ mode: "create" });
    await fireEvent.click(
      screen.getByRole("button", { name: "Add a credential" }),
    );
    const editor = await screen.findByRole("form", {
      name: "Add a credential",
    });
    await fireEvent.click(
      within(editor).getByRole("button", { name: "Cancel" }),
    );
    expect(screen.queryByRole("form", { name: "Add a credential" })).toBeNull();
    expect(
      screen.getByRole("button", { name: "Add a credential" }),
    ).toBeInTheDocument();
    expect(screen.getByText(/None yet/)).toBeInTheDocument();
  });

  it("says an identity may have no credential yet", () => {
    mount({ mode: "create" });
    expect(screen.getByText(/None yet/)).toBeInTheDocument();
  });
});

describe("a token pasted into the dialog", () => {
  async function pasteOne() {
    await fireEvent.click(
      screen.getByRole("button", { name: "Add a credential" }),
    );
    await fireEvent.click(screen.getByLabelText("Paste a token"));
    await type("Token", "ghp_x");
    await fireEvent.click(
      screen.getByRole("button", { name: "Add credential" }),
    );
    await screen.findByRole("button", { name: /^Remove Pasted token/ });
  }

  it("is taken back when the dialog is cancelled", async () => {
    mount({ mode: "create" });
    await pasteOne();
    expect(api.tokens).toHaveLength(1);
    await fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(api.tokens).toHaveLength(0));
  });

  it("is taken back when its credential is removed again", async () => {
    mount({ mode: "create" });
    await pasteOne();
    await fireEvent.click(
      screen.getByRole("button", { name: /^Remove Pasted token/ }),
    );
    await waitFor(() => expect(api.tokens).toHaveLength(0));
    expect(screen.getByText(/None yet/)).toBeInTheDocument();
  });

  it("stays when the identity is saved", async () => {
    mount({ mode: "create" });
    await type("Identity name", "Home");
    await fireEvent.input(screen.getByLabelText("Author name"), {
      target: { value: "A" },
    });
    await fireEvent.input(screen.getByLabelText("Author email"), {
      target: { value: "a@b.example" },
    });
    await pasteOne();
    await fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(api.tokens).toHaveLength(1);
  });
});

describe("closing while a save is running", () => {
  async function pasteAndSave() {
    mount({ mode: "create" });
    await type("Identity name", "Home");
    await fireEvent.input(screen.getByLabelText("Author name"), {
      target: { value: "A" },
    });
    await fireEvent.input(screen.getByLabelText("Author email"), {
      target: { value: "a@b.example" },
    });
    await fireEvent.click(
      screen.getByRole("button", { name: "Add a credential" }),
    );
    await fireEvent.click(screen.getByLabelText("Paste a token"));
    await type("Token", "ghp_x");
    await fireEvent.click(
      screen.getByRole("button", { name: "Add credential" }),
    );
    await screen.findByRole("button", { name: /^Remove Pasted token/ });
    let release: () => void = () => {};
    const gate = new Promise<void>((done) => (release = done));
    const real = store.create.bind(store);
    vi.spyOn(store, "create").mockImplementation(async (request) => {
      await gate;
      return real(request);
    });
    await fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    await fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    return release;
  }

  it("does not take back the tokens the saved identity points at", async () => {
    const release = await pasteAndSave();
    release();
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    await Promise.resolve();
    expect(api.tokens).toHaveLength(1);
  });

  it("takes the tokens back when that save then fails", async () => {
    const release = await pasteAndSave();
    api.refuse = { status: 422, message: "no" };
    release();
    await waitFor(() => expect(api.tokens).toHaveLength(0));
    expect(onSaved).not.toHaveBeenCalled();
  });
});

describe("editing an identity", () => {
  const existing = () =>
    identity(5, {
      label: "Work",
      credentials: [
        credential({
          source: ghSource("tijs-work"),
          owners: ["acme"],
          rest: false,
        }),
        credential({
          host: "dev.azure.com",
          source: {
            kind: "stored",
            id: "tok-old",
            host: "dev.azure.com",
            org: "contoso",
          },
          owners: ["contoso"],
          rest: false,
        }),
      ],
    });

  it("starts from the identity and saves a replaced credential list", async () => {
    api.identities = [existing()];
    await store.refresh();
    mount({ mode: "edit", identity: store.identities[0] as never });
    expect(dialog()).toHaveTextContent("Edit identity");
    expect(screen.getByLabelText("Identity name")).toHaveValue("Work");
    await fireEvent.click(screen.getByRole("button", { name: /^Remove gh/ }));
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(store.identities[0]!.credentials).toHaveLength(1);
    expect(api.bodies.at(-1)).toMatchObject({ label: "Work" });
  });

  it("narrows a credential's coverage without the token being pasted again", async () => {
    api.identities = [existing()];
    await store.refresh();
    mount({ mode: "edit", identity: store.identities[0] as never });
    const before = api.tokens.length;
    await fireEvent.click(
      screen.getByRole("button", { name: /^Change coverage of gh/ }),
    );
    expect(screen.getByLabelText(/Owners or organisations/)).toHaveValue(
      "acme",
    );
    await type(/Owners or organisations/, "acme, acme-labs");
    await fireEvent.click(
      screen.getByRole("button", { name: "Change coverage" }),
    );
    expect(dialog()).toHaveTextContent("acme, acme-labs");
    expect(screen.queryByLabelText("Token")).not.toBeInTheDocument();
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(api.tokens).toHaveLength(before);
    expect(store.identities[0]!.credentials[0]).toMatchObject({
      source: ghSource("tijs-work"),
      covers: { owners: ["acme", "acme-labs"], rest_of_host: false },
    });
    expect(store.identities[0]!.credentials[1]!.source).toMatchObject({
      id: "tok-old",
    });
  });

  it("refuses coverage that names nothing or a bad name, and cancels", async () => {
    api.identities = [existing()];
    await store.refresh();
    mount({ mode: "edit", identity: store.identities[0] as never });
    const change = () =>
      screen.getByRole("button", { name: /^Change coverage of gh/ });
    await fireEvent.click(change());
    await type(/Owners or organisations/, "");
    await fireEvent.click(
      screen.getByRole("button", { name: "Change coverage" }),
    );
    expect(screen.getByRole("alert")).toHaveTextContent("Name an owner");
    await fireEvent.click(screen.getByLabelText("The rest of github.com"));
    await fireEvent.click(screen.getByLabelText("The rest of github.com"));
    await type(/Owners or organisations/, "a b!");
    await fireEvent.click(
      screen.getByRole("button", { name: "Change coverage" }),
    );
    expect(screen.getByRole("alert")).toHaveTextContent("is not a user");
    await fireEvent.click(
      within(screen.getByRole("form", { name: "Change coverage" })).getByRole(
        "button",
        { name: "Cancel" },
      ),
    );
    expect(screen.queryByLabelText(/Owners or organisations/)).toBeNull();
    expect(dialog()).toHaveTextContent("gh · tijs-work · github.com: acme");
  });

  it("widens a credential to the rest of its host", async () => {
    api.identities = [existing()];
    await store.refresh();
    mount({ mode: "edit", identity: store.identities[0] as never });
    await fireEvent.click(
      screen.getByRole("button", { name: /^Change coverage of gh/ }),
    );
    await fireEvent.click(screen.getByLabelText("The rest of github.com"));
    await fireEvent.click(
      screen.getByRole("button", { name: "Change coverage" }),
    );
    expect(dialog()).toHaveTextContent("acme and the rest of github.com");
  });

  it("closes the coverage form when its credential is removed, not another's", async () => {
    api.identities = [existing()];
    await store.refresh();
    mount({ mode: "edit", identity: store.identities[0] as never });
    await fireEvent.click(
      screen.getByRole("button", { name: /^Change coverage of gh/ }),
    );
    await fireEvent.click(
      screen.getByRole("button", { name: /^Remove Pasted/ }),
    );
    expect(screen.getByLabelText(/Owners or organisations/)).toBeVisible();
    await fireEvent.click(screen.getByRole("button", { name: /^Remove gh/ }));
    expect(screen.queryByLabelText(/Owners or organisations/)).toBeNull();
  });

  it("leaves the token of a credential the save took away to the host, which keeps one another identity still reads", async () => {
    api.identities = [existing()];
    api.tokens = ["tok-old"];
    await store.refresh();
    mount({ mode: "edit", identity: store.identities[0] as never });
    await fireEvent.click(
      screen.getByRole("button", { name: /^Remove Pasted token/ }),
    );
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    await Promise.resolve();
    expect(api.calls.filter((c) => c.startsWith("DELETE"))).toEqual([]);
    expect(api.tokens).toEqual(["tok-old"]);
  });

  it("keeps the existing token when the edit is cancelled", async () => {
    api.identities = [existing()];
    api.tokens = ["tok-old"];
    await store.refresh();
    mount({ mode: "edit", identity: store.identities[0] as never });
    await fireEvent.click(
      screen.getByRole("button", { name: /^Remove Pasted token/ }),
    );
    await fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await Promise.resolve();
    expect(api.tokens).toEqual(["tok-old"]);
  });

  it("keeps what was typed when the store hands over a fresh copy of the identity", async () => {
    api.identities = [existing()];
    await store.refresh();
    const view = mount({
      mode: "edit",
      identity: store.identities[0] as never,
    });
    await type("Identity name", "Typed");
    await view.rerender({
      identity: JSON.parse(JSON.stringify(store.identities[0])) as never,
    });
    expect(screen.getByLabelText("Identity name")).toHaveValue("Typed");
  });

  it("lets the same name stand for itself", async () => {
    api.identities = [existing()];
    await store.refresh();
    mount({ mode: "edit", identity: store.identities[0] as never });
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
  });
});

describe("the author from the account", () => {
  const mine = profile({
    name: "Tijs Work",
    email: "1+tijs-work@users.noreply.github.com",
  });

  async function pick() {
    api.profiles[describeSource(ghSource("tijs-work"))] = mine;
    await fireEvent.click(
      screen.getByRole("button", { name: "Add a credential" }),
    );
    await fireEvent.click(
      await screen.findByLabelText(/tijs-work on github.com/),
    );
  }

  it("fills an empty author and offers nothing more once it matches", async () => {
    mount({ mode: "create" });
    await pick();
    await waitFor(() =>
      expect(screen.getByLabelText("Author name")).toHaveValue("Tijs Work"),
    );
    expect(screen.getByLabelText("Author email")).toHaveValue(
      "1+tijs-work@users.noreply.github.com",
    );
    expect(
      screen.queryByRole("button", {
        name: "Use this account's name and address",
      }),
    ).toBeNull();
  });

  it("leaves typed text alone and replaces it only when the button is pressed", async () => {
    mount({ mode: "create" });
    await type("Author name", "Tijs V");
    await pick();
    const use = await screen.findByRole("button", {
      name: "Use this account's name and address",
    });
    expect(screen.getByLabelText("Author name")).toHaveValue("Tijs V");
    // The empty address was filled, the typed name was not.
    expect(screen.getByLabelText("Author email")).toHaveValue(
      "1+tijs-work@users.noreply.github.com",
    );
    await fireEvent.click(use);
    expect(screen.getByLabelText("Author name")).toHaveValue("Tijs Work");
    expect(
      screen.queryByRole("button", {
        name: "Use this account's name and address",
      }),
    ).toBeNull();
  });

  it("offers an account's name to an identity that already has an author, and forgets it on reopening", async () => {
    api.identities = [identity(1, { label: "Work" })];
    await store.refresh();
    const view = mount({ mode: "edit", identity: api.identities[0] as never });
    await pick();
    await screen.findByRole("button", {
      name: "Use this account's name and address",
    });
    expect(screen.getByLabelText("Author name")).toHaveValue("Name 1");
    await view.rerender({ open: false });
    await view.rerender({ open: true });
    expect(
      screen.queryByRole("button", {
        name: "Use this account's name and address",
      }),
    ).toBeNull();
  });

  it("saves without the account's answer", async () => {
    api.profileGate = new Promise<void>(() => {});
    mount({ mode: "create" });
    await type("Identity name", "Work");
    await type("Author name", "Me");
    await type("Author email", "me@example.com");
    await pick();
    await fireEvent.click(
      screen.getByRole("button", { name: "Add credential" }),
    );
    await fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(store.identities).toHaveLength(1);
  });
});

describe("while a credential is being added or the request is out", () => {
  it("refuses Save while the Add-credential editor is open instead of dropping it", async () => {
    mount({ mode: "create" });
    await type("Identity name", "Side project");
    await fireEvent.input(screen.getByLabelText("Author name"), {
      target: { value: "Tijs Work" },
    });
    await fireEvent.input(screen.getByLabelText("Author email"), {
      target: { value: "tijs@acme.example" },
    });
    await fireEvent.click(
      screen.getByRole("button", { name: "Add a credential" }),
    );
    await fireEvent.click(
      await screen.findByLabelText(/tijs-work on github.com/),
    );
    await fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Add or cancel the credential you are adding first",
    );
    expect(onSaved).not.toHaveBeenCalled();
    expect(store.identities).toHaveLength(0);
  });

  it("disables the credential controls while Save is out", async () => {
    api.identities = [
      identity(5, { label: "Work", credentials: [credential()] }),
    ];
    await store.refresh();
    let release!: () => void;
    const out = new Promise<void>((r) => (release = r));
    const real = store.update.bind(store);
    store.update = (async (...args: Parameters<typeof real>) => {
      await out;
      return real(...args);
    }) as never;
    mount({ mode: "edit", identity: store.identities[0] as never });
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    for (const name of [/^Remove/, /^Change coverage/, /^Add a credential/]) {
      expect(screen.getByRole("button", { name })).toBeDisabled();
    }
    release();
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
  });
});
