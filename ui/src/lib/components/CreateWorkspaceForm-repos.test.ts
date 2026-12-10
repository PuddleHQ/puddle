// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import {
  credential,
  ghSource,
  identity,
} from "#lib/testing/fake-identities.ts";
import { FakeRepos, repoSource, repoView } from "#lib/testing/fake-repos.ts";
import { saveDraft } from "#lib/workspaces/draft.ts";
import { newRow } from "#lib/workspaces/repo-rows.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";
import { type ActionResult } from "#lib/stores/workspaces.svelte.ts";
import type { Identity } from "#lib/identities/model.ts";
import type { Workspace } from "#lib/workspaces/model.ts";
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

import {
  editRow,
  field,
  installReset,
  submit,
  type,
} from "./create-workspace-form-setup.ts";

installReset();

describe("CreateWorkspaceForm identities and repositories", () => {
  const work = identity(1, {
    label: "Work",
    credentials: [
      credential({
        source: ghSource("tijs-work"),
        owners: ["acme"],
        rest: false,
      }),
    ],
  });
  const personal = identity(2, {
    label: "Personal",
    is_default: false,
    credentials: [credential({ source: ghSource("tijs-demo"), rest: true })],
  });
  const ensureLoaded = vi.fn(async () => {});

  beforeEach(() => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "web", { identities: [2, 1] })];
    repos.sources = [repoSource({ repo_count: 1 })];
    h.repos = repos;
    ensureLoaded.mockClear();
    for (const t of [...toasts.items]) toasts.dismiss(t.id);
  });

  function open(
    prefill: {
      url: string;
      identity: number | null;
      pushBlock?: "archived" | "read" | null;
    } | null = null,
    result: ActionResult<Workspace> = {
      ok: true,
      value: workspace("web", { busy: "creating", status: "created" }),
    },
    store: {
      identities: Identity[];
      status?: "loading" | "ready" | "failed";
    } = { identities: [work, personal] },
  ) {
    const create = vi.fn(async (_body: unknown) => result);
    const onCreated = vi.fn();
    render(CreateWorkspaceForm, {
      props: {
        store: { create },
        identities: { ...store, ensureLoaded },
        prefill,
        onCreated,
      },
    } as never);
    return { create, onCreated };
  }

  const identityBox = () =>
    screen.getByRole("combobox", { name: "Git identity" });

  it("reads the identities when it opens", async () => {
    open();
    await screen.findByRole("region");
    expect(ensureLoaded).toHaveBeenCalled();
  });

  it("offers the identities that cover a typed address and chooses the one that covers its owner", async () => {
    open();
    await screen.findByRole("region");
    expect(identityBox()).toHaveDisplayValue("Let Puddle choose");
    expect(screen.queryByRole("group", { name: "Cover this repository" })).toBe(
      null,
    );
    await type("Git repository (HTTPS)", "https://github.com/acme/web");
    expect(identityBox()).toHaveDisplayValue("Work");
    const covering = screen.getByRole("group", {
      name: "Cover this repository",
    });
    expect(covering).toHaveTextContent("Work");
    expect(covering).toHaveTextContent("Personal");
    await type("Git repository (HTTPS)", "https://github.com/someone/else");
    expect(identityBox()).toHaveDisplayValue("Personal");
    // An identity that does not cover it is still on offer, under its own heading.
    await type("Git repository (HTTPS)", "https://gitlab.com/acme/web");
    expect(identityBox()).toHaveDisplayValue("Let Puddle choose");
    expect(
      screen.getByRole("group", { name: "Other identities" }),
    ).toBeVisible();
  });

  it("shows which identity the repository will get as the address and the pick change", async () => {
    open();
    await screen.findByRole("region");
    expect(screen.queryByText(/Uses |No identity covers/)).toBeNull();
    await type("Git repository (HTTPS)", "https://github.com/acme/web");
    expect(identityBox()).toHaveAccessibleDescription(
      "Uses Work: it covers acme on github.com.",
    );
    await type("Git repository (HTTPS)", "https://github.com/someone/else");
    expect(identityBox()).toHaveAccessibleDescription(
      "Uses Personal: it covers someone on github.com.",
    );
    // Nothing covers it: the default, with the consequence spelled out.
    await type("Git repository (HTTPS)", "https://gitlab.com/acme/web");
    expect(identityBox()).toHaveAccessibleDescription(
      /No identity covers acme on gitlab\.com, so Puddle uses the default, Work\. .*without a credential/,
    );
    await fireEvent.change(identityBox(), { target: { value: "2" } });
    expect(identityBox()).toHaveAccessibleDescription(
      /Uses Personal, which has no credential for acme on gitlab\.com/,
    );
    await fireEvent.change(identityBox(), { target: { value: "" } });
    expect(identityBox()).toHaveAccessibleDescription(/the default, Work/);
  });

  it("says a workspace gets no identity when there are none, and waits for the identities", async () => {
    open(null, undefined, { identities: [] });
    await screen.findByRole("region");
    await type("Git repository (HTTPS)", "https://github.com/acme/web");
    expect(identityBox()).toHaveAccessibleDescription(
      /no commit author and no credential/,
    );
    cleanup();
    open(null, undefined, { identities: [work], status: "loading" });
    await screen.findByRole("region");
    await editRow();
    await type("Git repository (HTTPS)", "https://github.com/acme/web");
    expect(identityBox()).not.toHaveAccessibleDescription();
  });

  it("lets a later row see the identities the earlier rows bring", async () => {
    const both = identity(3, {
      label: "Both",
      is_default: false,
      credentials: [credential({ rest: true })],
    });
    open(null, undefined, { identities: [work, personal, both] });
    await screen.findByRole("region");
    await type("Git repository (HTTPS)", "https://github.com/acme/web");
    await fireEvent.click(
      screen.getByRole("button", { name: "Add another repository" }),
    );
    // One editor is open at a time: after Add it is the second row's.
    const second = () => screen.getByRole("combobox", { name: "Git identity" });
    await type("Git repository (HTTPS)", "https://github.com/someone/else");
    // Personal and Both both cover "someone"; neither is on the list yet, so the first wins.
    expect(second()).toHaveAccessibleDescription(
      "Uses Personal: it covers someone on github.com.",
    );
    // Told to choose, the host prefers one already on the list: once the first repository takes
    // Both, the second gets it too.
    await fireEvent.change(second(), { target: { value: "" } });
    expect(second()).toHaveAccessibleDescription(
      "Uses Personal: it covers someone on github.com.",
    );
    await editRow(1);
    await fireEvent.change(
      screen.getByRole("combobox", { name: "Git identity" }),
      { target: { value: "3" } },
    );
    await editRow(2);
    expect(second()).toHaveAccessibleDescription(
      "Uses Both: it covers someone on github.com.",
    );
  });

  it('fills the repository from "Create a workspace for this" and chooses the identity that listed it', async () => {
    open({ url: "https://github.com/acme/web", identity: 2 });
    await screen.findByRole("region");
    expect(screen.getByTestId("repo-row")).toHaveTextContent(
      "https://github.com/acme/web",
    );
    expect(field("Git repository (HTTPS)").value).toBe(
      "https://github.com/acme/web",
    );
    expect(field("Name").value).toBe("web");
    expect(identityBox()).toHaveDisplayValue(
      /Personal \(listed this repository\)/,
    );
  });

  it("sends the identity the row shows, and one picked by hand in its place", async () => {
    const { create } = open({
      url: "https://github.com/acme/web",
      identity: 2,
    });
    await screen.findByRole("region");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalledTimes(1));
    expect(create.mock.calls[0]?.[0]).toMatchObject({
      repositories: [{ url: "https://github.com/acme/web", identity_id: 2 }],
    });
  });

  it("sends an identity picked by hand", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await type("Git repository (HTTPS)", "https://gitlab.com/acme/web");
    await fireEvent.change(identityBox(), { target: { value: "1" } });
    expect(identityBox()).toHaveDisplayValue("Work");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toMatchObject({
      repositories: [{ identity_id: 1 }],
    });
  });

  it("sends no identity when Puddle is told to choose", async () => {
    const { create } = open({
      url: "https://github.com/acme/web",
      identity: 1,
    });
    await screen.findByRole("region");
    await editRow();
    await fireEvent.change(identityBox(), { target: { value: "" } });
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toEqual({
      name: "web",
      repositories: [{ url: "https://github.com/acme/web" }],
    });
  });

  it("takes the repository and identity of a pick from the list, and moves focus to the name", async () => {
    open();
    await screen.findByRole("region");
    await fireEvent.click(screen.getByText("Choose from your repositories"));
    await fireEvent.click(
      await screen.findByRole("button", { name: /acme\/web/ }),
    );
    expect(field("Git repository (HTTPS)").value).toBe(
      "https://github.com/acme/web",
    );
    expect(field("Name")).toHaveFocus();
    expect(document.querySelector("details.picker")).toHaveAttribute("open");
    // The list names Personal first, so it listed the repository first.
    expect(identityBox()).toHaveDisplayValue(
      /Personal \(listed this repository\)/,
    );
  });

  it("greys out Push with the reason for an archived repository, and frees it when the address is typed over", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "old", { archived: true })];
    repos.sources = [repoSource({ repo_count: 1 })];
    h.repos = repos;
    open();
    await screen.findByRole("region");
    await fireEvent.click(screen.getByText("Choose from your repositories"));
    await fireEvent.click(
      await screen.findByRole("button", { name: /acme\/old/ }),
    );
    const push = screen.getByLabelText("Push");
    expect(push).toBeDisabled();
    expect(push).not.toBeChecked();
    expect(
      screen.getByText(/archived on its Git host, so it is read-only/),
    ).toBeInTheDocument();
    await type("Git repository (HTTPS)", "https://github.com/acme/web");
    expect(screen.getByLabelText("Push")).toBeEnabled();
    expect(screen.queryByText(/archived on its Git host/)).toBeNull();
  });

  it("greys out Push on a restored draft for an archived repository, with the reason a live pick gives", async () => {
    const repos = new FakeRepos();
    repos.repos = [
      repoView("acme", "old", { archived: true }),
      repoView("acme", "docs", { role: "read" }),
    ];
    repos.sources = [repoSource({ repo_count: 2 })];
    h.repos = repos;
    saveDraft({
      rows: [
        newRow(1, "https://github.com/acme/old.git"),
        newRow(2, "https://github.com/acme/docs"),
        newRow(3, "not an address"),
      ],
      name: "mine",
      nameTouched: true,
      image: "",
      memoryGib: "",
      cpusChosen: null,
      startFolder: "",
    });
    open();
    await screen.findByRole("region");
    await editRow(1);
    await vi.waitFor(() =>
      expect(screen.getByLabelText("Push")).toBeDisabled(),
    );
    expect(screen.getByLabelText("Push")).not.toBeChecked();
    expect(
      screen.getByText(/archived on its Git host, so it is read-only/),
    ).toBeInTheDocument();
    await editRow(2);
    expect(screen.getByLabelText("Push")).toBeDisabled();
    expect(
      screen.getByText(/can only read this repository/),
    ).toBeInTheDocument();
    // An address that does not parse names no repository, so nothing blocks its push.
    await editRow(3);
    expect(screen.getByLabelText("Push")).toBeEnabled();
  });

  it("greys out Push for a repository the account can only read", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "docs", { role: "read" })];
    repos.sources = [repoSource({ repo_count: 1 })];
    h.repos = repos;
    open();
    await screen.findByRole("region");
    await fireEvent.click(screen.getByText("Choose from your repositories"));
    await fireEvent.click(
      await screen.findByRole("button", { name: /acme\/docs/ }),
    );
    expect(screen.getByLabelText("Push")).toBeDisabled();
    expect(
      screen.getByText(/can only read this repository/),
    ).toBeInTheDocument();
  });

  it("greys out Push for a repository handed in as archived and sends the block with the create", async () => {
    const { create } = open({
      url: "https://github.com/acme/old",
      identity: 1,
      pushBlock: "archived",
    });
    await screen.findByRole("region");
    await editRow();
    expect(screen.getByLabelText("Push")).toBeDisabled();
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toMatchObject({
      repositories: [
        {
          url: "https://github.com/acme/old",
          push: false,
          push_block: "archived",
        },
      ],
    });
  });

  it("forgets the identity that listed it when the address is typed over", async () => {
    open({ url: "https://github.com/acme/web", identity: 2 });
    await screen.findByRole("region");
    await editRow();
    await type("Git repository (HTTPS)", "https://github.com/acme/api");
    expect(identityBox()).toHaveDisplayValue("Work");
    expect(screen.queryByText(/listed this repository/)).toBeNull();
  });
});

describe("CreateWorkspaceForm with several repositories", () => {
  const url = (n: number) =>
    within(row(n)).getByLabelText("Git repository (HTTPS)") as HTMLInputElement;
  const row = (n: number) =>
    screen.getByRole("group", { name: `Repository ${n}` });
  const part = (n: number, label: string) =>
    within(row(n)).getByLabelText(label) as HTMLInputElement;
  const typeIn = async (n: number, label: string, value: string) => {
    await editRow(n);
    await fireEvent.input(part(n, label), { target: { value } });
  };
  const setUrl = async (n: number, value: string) => {
    await editRow(n);
    await fireEvent.input(url(n), { target: { value } });
  };
  const add = () =>
    screen.getByRole("button", {
      name: /Add (another|a) repository/,
    });

  function open(
    result: ActionResult<Workspace> = {
      ok: true,
      value: workspace("api", { busy: "creating", status: "created" }),
    },
  ) {
    const create = vi.fn(async (_body: unknown) => result);
    render(CreateWorkspaceForm, {
      props: {
        store: { create },
        identities: { identities: [], ensureLoaded: async () => {} },
      },
    } as never);
    return { create };
  }

  beforeEach(() => {
    h.repos = new FakeRepos();
    h.rowLimit = undefined;
    for (const t of [...toasts.items]) toasts.dismiss(t.id);
  });

  it("adds a row and puts focus on its address; Remove puts focus on the next row's address, or on Add", async () => {
    open();
    await screen.findByRole("region");
    await fireEvent.click(add());
    await vi.waitFor(() => expect(url(2)).toHaveFocus());
    await fireEvent.click(add());
    await vi.waitFor(() => expect(url(3)).toHaveFocus());
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove repository 2" }),
    );
    // Row 3 is row 2 now, and its Edit button has the focus.
    await vi.waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Edit repository 2" }),
      ).toHaveFocus(),
    );
    expect(
      screen.queryByRole("button", { name: "Edit repository 3" }),
    ).toBeNull();
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove repository 2" }),
    );
    await vi.waitFor(() => expect(add()).toHaveFocus());
  });

  it("starts with one empty repository open, so one repository costs no extra click", async () => {
    open();
    await screen.findByRole("region");
    expect(screen.getAllByTestId("repo-row")).toHaveLength(1);
    expect(screen.getByTestId("repo-row")).toHaveTextContent("No address yet");
    expect(screen.getByTestId("repo-row")).toHaveTextContent("Default branch");
    expect(url(1)).toHaveFocus();
  });

  it("shows one line per repository and opens one editor at a time with Edit and Done", async () => {
    open();
    await screen.findByRole("region");
    await setUrl(1, "https://github.com/acme/api.git");
    await fireEvent.click(add());
    await setUrl(2, "https://github.com/acme/web.git");
    const lines = screen.getAllByTestId("repo-row");
    expect(lines).toHaveLength(2);
    expect(lines[0]).toHaveTextContent("https://github.com/acme/api.git");
    expect(lines[0]).toHaveTextContent("Default branch");
    expect(lines[0]).toHaveTextContent("api");
    expect(lines[1]).toHaveTextContent("https://github.com/acme/web.git");
    // The second row's fields are open; the first row's are not.
    expect(screen.getAllByLabelText("Git repository (HTTPS)")).toHaveLength(1);
    await editRow(1);
    expect(url(1).value).toBe("https://github.com/acme/api.git");
    expect(screen.queryByRole("group", { name: "Repository 2" })).toBeNull();
    await fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.queryByLabelText("Git repository (HTTPS)")).toBeNull();
    await vi.waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Edit repository 1" }),
      ).toHaveFocus(),
    );
  });

  it("closes an open row when its Edit button is clicked again", async () => {
    open();
    await screen.findByRole("region");
    await setUrl(1, "https://github.com/acme/api.git");
    const edit = screen.getByRole("button", { name: "Edit repository 1" });
    expect(edit).toHaveAttribute("aria-expanded", "true");
    await fireEvent.click(edit);
    expect(screen.queryByLabelText("Git repository (HTTPS)")).toBeNull();
    expect(edit).toHaveAttribute("aria-expanded", "false");
  });

  it("shows what is wrong with a closed row in its line, and Create opens that row", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await setUrl(1, "ftp://x/y");
    await fireEvent.click(add());
    await setUrl(2, "https://github.com/acme/web.git");
    expect(screen.getAllByTestId("repo-row")[0]).toHaveTextContent("https://");
    expect(screen.queryByDisplayValue("ftp://x/y")).toBeNull();
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(url(1)).toHaveFocus());
    expect(create).not.toHaveBeenCalled();
  });

  it("never repeats a typed user name or password in the row's line", async () => {
    open();
    await screen.findByRole("region");
    await setUrl(
      1,
      "https://acme:s3cret-pat@dev.azure.com/acme/shop/_git/shop-api",
    );
    await fireEvent.click(add());
    const line = screen.getAllByTestId("repo-row")[0]!;
    expect(line).toHaveTextContent(
      "https://dev.azure.com/acme/shop/_git/shop-api",
    );
    expect(line).not.toHaveTextContent("s3cret-pat");
  });

  it("removes the open row and leaves the others as lines", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await setUrl(1, "https://github.com/acme/api.git");
    await fireEvent.click(add());
    await setUrl(2, "https://github.com/acme/web.git");
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove repository 2" }),
    );
    expect(screen.getAllByTestId("repo-row")).toHaveLength(1);
    expect(screen.queryByLabelText("Git repository (HTTPS)")).toBeNull();
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toMatchObject({
      repositories: [{ url: "https://github.com/acme/api.git" }],
    });
  });

  it("says an empty list makes an ordinary workspace, and sends an empty list", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove repository 1" }),
    );
    expect(
      screen.getByText(/No repository: this makes an ordinary/),
    ).toBeVisible();
    expect(add()).toHaveTextContent("Add a repository");
    await type("Name", "scratch");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toEqual({
      name: "scratch",
      repositories: [],
    });
  });

  it("names the workspace after the first repository only", async () => {
    open();
    await screen.findByRole("region");
    await fireEvent.click(add());
    await setUrl(2, "https://github.com/acme/second.git");
    expect(field("Name").value).toBe("");
    await setUrl(1, "https://github.com/acme/first.git");
    expect(field("Name").value).toBe("first");
  });

  it("sends each row with its directory and switches, and the start folder", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await setUrl(1, "https://github.com/acme/api.git");
    await fireEvent.click(add());
    await setUrl(2, "https://github.com/acme/web.git");
    await typeIn(2, "Directory", " frontend ");
    await fireEvent.click(
      within(row(2)).getByRole("checkbox", { name: "Push" }),
    );
    await type("Start folder", " api/src ");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toEqual({
      name: "api",
      repositories: [
        { url: "https://github.com/acme/api.git" },
        {
          url: "https://github.com/acme/web.git",
          directory: "frontend",
          push: false,
        },
      ],
      start_folder: "api/src",
    });
  });

  it("offers no Pull switch and never sends pull", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await setUrl(1, "https://github.com/acme/api.git");
    expect(within(row(1)).queryByRole("checkbox", { name: "Pull" })).toBeNull();
    expect(
      within(row(1)).getByRole("checkbox", { name: "Push" }),
    ).toBeChecked();
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toEqual({
      name: "api",
      repositories: [{ url: "https://github.com/acme/api.git" }],
    });
  });

  it("puts focus on the name when only the name is wrong", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await setUrl(1, "https://github.com/acme/api.git");
    await type("Name", "");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(field("Name")).toHaveFocus());
    expect(field("Name")).toHaveAttribute("aria-invalid", "true");
    expect(create).not.toHaveBeenCalled();
  });

  it("takes a pick from the list in a later row and moves focus to that row's directory", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "web")];
    repos.sources = [repoSource({ repo_count: 1 })];
    h.repos = repos;
    open();
    await screen.findByRole("region");
    await fireEvent.click(add());
    await vi.waitFor(() => expect(url(2)).toHaveFocus());
    await fireEvent.click(
      within(row(2)).getByText("Choose from your repositories"),
    );
    await fireEvent.click(
      await screen.findByRole("button", { name: /acme\/web/ }),
    );
    expect(url(2).value).toBe("https://github.com/acme/web");
    await vi.waitFor(() => expect(part(2, "Directory")).toHaveFocus());
  });

  it("flags two rows that share a directory as you type, naming a free one, and clears it when one changes", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await fireEvent.click(add());
    await setUrl(1, "https://github.com/acme/api.git");
    await setUrl(2, "https://gitlab.com/other/api.git");
    expect(part(2, "Directory")).toHaveAttribute("aria-invalid", "true");
    await editRow(1);
    expect(part(1, "Directory")).toHaveAttribute("aria-invalid", "true");
    await editRow(2);
    expect(within(row(2)).getByRole("alert")).toHaveTextContent(
      "Repository 1, the earlier one, also goes into api. Use another directory, such as api-2.",
    );
    await setUrl(1, "");
    await setUrl(1, "https://github.com/acme/api.git");
    await typeIn(2, "Directory", "api-2");
    expect(part(2, "Directory")).not.toHaveAttribute("aria-invalid");
    await editRow(1);
    expect(part(1, "Directory")).not.toHaveAttribute("aria-invalid");
    expect(create).not.toHaveBeenCalled();
  });

  it("refuses a submit with a clash, a bad address or a bad directory, and focuses the first", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await fireEvent.click(add());
    await setUrl(1, "https://github.com/acme/api.git");
    await setUrl(2, "https://gitlab.com/other/api.git");
    await fireEvent.click(submit());
    expect(part(1, "Directory")).toHaveFocus();
    expect(create).not.toHaveBeenCalled();
    await typeIn(1, "Directory", "-bad");
    await fireEvent.click(submit());
    expect(within(row(1)).getAllByRole("alert")[0]).toHaveTextContent(
      "Don't start with a dot or a hyphen.",
    );
    await typeIn(1, "Directory", "");
    await typeIn(2, "Directory", "other");
    await setUrl(2, "ftp://x/y");
    await fireEvent.click(submit());
    expect(url(2)).toHaveFocus();
    expect(within(row(2)).getByRole("alert")).toHaveTextContent("https://");
  });

  it("refuses the same repository in two spellings", async () => {
    open();
    await screen.findByRole("region");
    await fireEvent.click(add());
    await setUrl(1, "https://github.com/Acme/API.git");
    await setUrl(2, "https://github.com/acme/api/");
    await typeIn(2, "Directory", "other");
    await fireEvent.click(submit());
    expect(within(row(2)).getByRole("alert")).toHaveTextContent(
      "This is the same repository as repository 1. List it once.",
    );
    expect(url(2)).toHaveFocus();
  });

  it("checks the start folder as you type and opens the options when it is refused", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await setUrl(1, "https://github.com/acme/api.git");
    await type("Start folder", "../escape");
    expect(field("Start folder")).toHaveAttribute("aria-invalid", "true");
    await fireEvent.click(submit());
    expect(field("Start folder")).toHaveFocus();
    expect(create).not.toHaveBeenCalled();
  });

  it("puts a refusal that names a repository at that row", async () => {
    open({
      ok: false,
      message:
        "repositories 1 (https://github.com/acme/api.git) and 2 (https://gitlab.com/o/api.git) both go into api; give one of them another directory, such as api-2",
      field: "repo_url",
      at: { row: 2, input: "directory" },
    });
    await screen.findByRole("region");
    await fireEvent.click(add());
    await setUrl(1, "https://github.com/acme/api.git");
    await setUrl(2, "https://gitlab.com/o/api.git");
    await typeIn(1, "Directory", "one");
    await typeIn(2, "Directory", "two");
    await fireEvent.click(submit());
    await vi.waitFor(() =>
      expect(within(row(2)).getByRole("alert")).toHaveTextContent(
        "both go into api",
      ),
    );
    expect(part(2, "Directory")).toHaveFocus();
  });

  it("keeps the rows as they were while the create request is out, so a refusal lands on the row it names", async () => {
    let finish!: (r: ActionResult<Workspace>) => void;
    const create = vi.fn(
      () => new Promise<ActionResult<Workspace>>((r) => (finish = r)),
    );
    render(CreateWorkspaceForm, {
      props: {
        store: { create },
        identities: { identities: [], ensureLoaded: async () => {} },
      },
    } as never);
    await screen.findByRole("region");
    await fireEvent.click(add());
    await fireEvent.click(add());
    await setUrl(1, "https://github.com/acme/a.git");
    await setUrl(2, "https://github.com/acme/b.git");
    await setUrl(3, "https://github.com/acme/c.git");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalledTimes(1));
    expect(url(3)).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "Remove repository 1" }),
    ).toBeDisabled();
    expect(add()).toBeDisabled();
    finish({
      ok: false,
      message: "repository 2 cannot be reached",
      field: "repo_url",
      at: { row: 2, input: "url" },
    });
    await vi.waitFor(() =>
      expect(url(2)).toHaveAttribute("aria-invalid", "true"),
    );
    expect(url(2).value).toBe("https://github.com/acme/b.git");
    expect(screen.getAllByTestId("repo-row")[2]).not.toHaveTextContent(
      "cannot be reached",
    );
  });

  it("puts a refusal about an address at the form when it names no row of several", async () => {
    open({ ok: false, message: "the host is unreachable", field: "repo_url" });
    await screen.findByRole("region");
    await fireEvent.click(add());
    await setUrl(2, "https://github.com/acme/web.git");
    await setUrl(1, "https://github.com/acme/api.git");
    await fireEvent.click(submit());
    await vi.waitFor(() =>
      expect(screen.getByRole("alert")).toHaveTextContent("unreachable"),
    );
  });

  it("puts a refusal about the start folder at its field", async () => {
    open({
      ok: false,
      message: "the start folder is odd",
      field: "start_folder",
    });
    await screen.findByRole("region");
    await setUrl(1, "https://github.com/acme/api.git");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(field("Start folder")).toHaveFocus());
    expect(screen.getByRole("alert")).toHaveTextContent(
      "the start folder is odd",
    );
  });

  it("gives one warning for the repositories no identity covers, and counts the rest", async () => {
    const one = "No identity covers github.com/a, so it got Personal.";
    const { create } = open({
      ok: true,
      value: workspace("made", {
        identities: [
          { identity: "Personal", basis: "default", warning: one },
          { identity: "Work", basis: "covers", warning: null },
          { identity: "Personal", basis: "default", warning: "x" },
          { identity: "Personal", basis: "default", warning: "y" },
        ],
      }),
    });
    await screen.findByRole("region");
    await setUrl(1, "https://github.com/a/api.git");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    await vi.waitFor(() => expect(toasts.items).toHaveLength(1));
    expect(toasts.items[0]?.message).toBe(
      `${one} 2 more repositories have the same trouble.`,
    );
  });

  it("says 'repository has' for a single other warning", async () => {
    open({
      ok: true,
      value: workspace("made", {
        identities: [
          { identity: "P", basis: "default", warning: "A." },
          { identity: "P", basis: "default", warning: "B." },
        ],
      }),
    });
    await screen.findByRole("region");
    await setUrl(1, "https://github.com/a/api.git");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(toasts.items).toHaveLength(1));
    expect(toasts.items[0]?.message).toBe(
      "A. 1 more repository has the same trouble.",
    );
  });

  it("stops adding at the row limit", async () => {
    h.rowLimit = 4;
    open();
    await screen.findByRole("region");
    const button = add();
    for (let i = 1; i < 4; i++) await fireEvent.click(button);
    expect(screen.getAllByTestId("repo-row")).toHaveLength(4);
    expect(button).toBeDisabled();
    await fireEvent.click(button);
    expect(screen.getAllByTestId("repo-row")).toHaveLength(4);
  });
});

describe("CreateWorkspaceForm host check", () => {
  it("names the new host and greys out Create while a rule blocks one", async () => {
    const hostCheck = vi.fn(async (urls: string[]) => [
      urls[0]?.includes("blocked")
        ? {
            host: "blocked.example",
            state: "blocked" as const,
            blocked_by: "Blocked by rule 7.",
          }
        : { host: "github.com", state: "new" as const, blocked_by: null },
    ]);
    const create = vi.fn(async () => ({
      ok: true as const,
      value: workspace("made", { busy: "creating", status: "created" }),
    }));
    render(CreateWorkspaceForm, {
      props: { store: { create }, hostCheck },
    } as never);
    await screen.findByRole("region", { name: "New workspace" });
    await type("Git repository (HTTPS)", "https://github.com/acme/web.git");
    expect(await screen.findByTestId("hosts-new")).toHaveTextContent(
      "github.com",
    );
    expect(submit()).toBeEnabled();
    await type("Git repository (HTTPS)", "https://blocked.example/a/b.git");
    expect(await screen.findByTestId("hosts-blocked")).toHaveTextContent(
      "Blocked by rule 7.",
    );
    expect(submit()).toBeDisabled();
  });

  it("tells the user which hosts the create allowed", async () => {
    const create = vi.fn(async () => ({
      ok: true as const,
      value: {
        ...workspace("made", { busy: "creating", status: "created" }),
        allowed_hosts: [{ host: "github.com", rule_id: 9 }],
      },
    }));
    render(CreateWorkspaceForm, {
      props: { store: { create }, hostCheck: async () => [] },
    } as never);
    await screen.findByRole("region", { name: "New workspace" });
    await type("Git repository (HTTPS)", "https://github.com/acme/web.git");
    await fireEvent.click(submit());
    await vi.waitFor(() =>
      expect(
        toasts.items.some((t) => /allowed github\.com/.test(t.message)),
      ).toBe(true),
    );
  });
});
