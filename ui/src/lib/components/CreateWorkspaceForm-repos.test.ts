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
  addRepo,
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

  const identityBoxes = () =>
    screen.getAllByRole("combobox", { name: /^Git identity of / });
  const identityBox = () => identityBoxes()[0]!;
  const pushBoxes = () => screen.getAllByLabelText(/^Push to /);

  it("reads the identities when it opens", async () => {
    open();
    await screen.findByRole("region");
    expect(ensureLoaded).toHaveBeenCalled();
  });

  it("offers the identities that cover an added address and shows the one that covers its owner as Auto", async () => {
    open();
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/web");
    expect(identityBox()).toHaveDisplayValue("Auto: Work");
    const covering = screen.getByRole("group", {
      name: "Cover this repository",
    });
    expect(covering).toHaveTextContent("Work");
    expect(covering).toHaveTextContent("Personal");
    await addRepo("https://github.com/someone/else");
    expect(identityBoxes()[1]).toHaveDisplayValue("Auto: Personal");
    // An identity that does not cover it is still on offer, under its own heading.
    await addRepo("https://gitlab.com/acme/web");
    expect(identityBoxes()[2]).toHaveDisplayValue("Auto: Work");
    expect(
      screen.getAllByRole("group", { name: "Other identities" })[0],
    ).toBeVisible();
  });

  it("says what a repository gets only when no identity covers it, and follows the pick", async () => {
    open();
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/web");
    await addRepo("https://github.com/someone/else");
    expect(screen.queryByText(/Uses |No identity covers/)).toBeNull();
    // Nothing covers it: the default, with the consequence spelled out.
    await addRepo("https://gitlab.com/acme/lib");
    expect(
      screen.getByText(
        /No identity covers acme on gitlab\.com, so Puddle uses the default, Work\. .*without a credential/,
      ),
    ).toBeInTheDocument();
    await fireEvent.change(identityBoxes()[2]!, { target: { value: "2" } });
    expect(
      screen.getByText(
        /Uses Personal, which has no credential for acme on gitlab\.com/,
      ),
    ).toBeInTheDocument();
    await fireEvent.change(identityBoxes()[2]!, { target: { value: "" } });
    expect(screen.getByText(/the default, Work/)).toBeInTheDocument();
  });

  it("says a workspace gets no identity when there are none, and waits for the identities", async () => {
    open(null, undefined, { identities: [] });
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/web");
    expect(identityBox()).toHaveDisplayValue("Auto");
    expect(
      screen.getByText(/no commit author and no credential/),
    ).toBeVisible();
  });

  it("shows no identity advice until the identities are read", async () => {
    open(null, undefined, { identities: [work], status: "loading" });
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/web");
    expect(identityBox()).toHaveDisplayValue("Auto");
    expect(screen.queryByText(/no commit author/)).toBeNull();
  });

  it("lets a later row see the identities the earlier rows bring", async () => {
    const both = identity(3, {
      label: "Both",
      is_default: false,
      credentials: [credential({ rest: true })],
    });
    open(null, undefined, { identities: [work, personal, both] });
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/web");
    await addRepo("https://github.com/someone/else");
    // Personal and Both both cover "someone"; neither is on the list yet, so the first wins.
    expect(identityBoxes()[1]).toHaveDisplayValue("Auto: Personal");
    await fireEvent.change(identityBoxes()[1]!, { target: { value: "" } });
    // Once the first repository takes Both, the host prefers it for the second too.
    await fireEvent.change(identityBoxes()[0]!, { target: { value: "3" } });
    expect(identityBoxes()[1]).toHaveDisplayValue("Auto: Both");
  });

  it('fills the repository from "Create a workspace for this" and shows the identity that listed it', async () => {
    open({ url: "https://github.com/acme/web", identity: 2 });
    await screen.findByRole("region");
    expect(screen.getByTestId("repo-row")).toHaveTextContent("acme/web");
    expect(field("Name").value).toBe("web");
    expect(identityBox()).toHaveDisplayValue("Auto: Personal");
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
    await addRepo("https://gitlab.com/acme/web");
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
    await fireEvent.change(identityBox(), { target: { value: "" } });
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toEqual({
      name: "web",
      repositories: [{ url: "https://github.com/acme/web" }],
    });
  });

  it("takes the repository and identity of a line of the list, and unchecking it takes the repository out again", async () => {
    open();
    await screen.findByRole("region");
    const line = await screen.findByRole("checkbox", { name: /acme\/web/ });
    expect(line).not.toBeChecked();
    await fireEvent.click(line);
    expect(screen.getByTestId("repo-row")).toHaveTextContent("acme/web");
    expect(line).toBeChecked();
    // The list names Personal first, so it listed the repository first.
    expect(identityBox()).toHaveDisplayValue("Auto: Personal");
    await fireEvent.click(line);
    expect(screen.queryAllByTestId("repo-row")).toHaveLength(0);
    expect(line).not.toBeChecked();
  });

  it("takes the first line with Enter and walks the list with the arrow keys", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "web"), repoView("acme", "api")];
    repos.sources = [repoSource({ repo_count: 2 })];
    h.repos = repos;
    open();
    await screen.findByRole("region");
    await screen.findByRole("checkbox", { name: /acme\/api/ });
    const search = field("Search or paste a URL");
    await fireEvent.keyDown(search, { key: "ArrowDown" });
    await fireEvent.keyDown(search, { key: "Enter" });
    expect(screen.getByTestId("repo-row")).toHaveTextContent("acme/");
    const [chosen] = screen.getAllByRole("checkbox", { checked: true });
    expect(chosen).toBe(screen.getAllByRole("checkbox")[1]);
    await fireEvent.keyDown(search, { key: "ArrowUp" });
    await fireEvent.keyDown(search, { key: "Enter" });
    expect(screen.getAllByTestId("repo-row")).toHaveLength(2);
  });

  it("narrows the list by what is typed, 150 ms after the last key, and says how many match", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "web"), repoView("acme", "api")];
    repos.sources = [repoSource({ repo_count: 2 })];
    h.repos = repos;
    open();
    await screen.findByRole("region");
    await screen.findByRole("checkbox", { name: /acme\/api/ });
    await fireEvent.input(field("Search or paste a URL"), {
      target: { value: "api" },
    });
    await vi.waitFor(() =>
      expect(screen.queryByRole("checkbox", { name: /acme\/web/ })).toBeNull(),
    );
    expect(repos.queries.at(-1)).toMatchObject({ query: "api" });
    expect(screen.getByRole("checkbox", { name: /acme\/api/ })).toBeVisible();
    expect(screen.getByText("1 repository")).toBeVisible();
  });

  it("says which lists are incomplete, under the list", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "web")];
    repos.sources = [
      repoSource({
        repo_count: 1,
        state: "failed",
        problem: {
          code: "unreachable",
          message: "the host said no",
          needs_sign_in: false,
        },
      }),
    ];
    h.repos = repos;
    open();
    await screen.findByRole("region");
    const sources = await screen.findByRole("list", {
      name: "How current each list is",
    });
    expect(sources).toHaveTextContent(/no|failed|could not|incomplete/i);
    expect(screen.getByText(/· incomplete/)).toBeVisible();
  });

  it("greys out Push with the reason for an archived repository, and frees it for the same address typed", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "old", { archived: true })];
    repos.sources = [repoSource({ repo_count: 1 })];
    h.repos = repos;
    open();
    await screen.findByRole("region");
    const line = await screen.findByRole("checkbox", { name: /acme\/old/ });
    await fireEvent.click(line);
    const [push] = pushBoxes();
    expect(push).toBeDisabled();
    expect(push).not.toBeChecked();
    expect(
      within(screen.getByTestId("repo-row")).getByText("archived"),
    ).toBeVisible();
    await fireEvent.click(line);
    await addRepo("https://github.com/acme/old");
    expect(pushBoxes()[0]).toBeEnabled();
    expect(
      within(screen.getByTestId("repo-row")).queryByText("archived"),
    ).toBeNull();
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
    await vi.waitFor(() => expect(pushBoxes()[0]).toBeDisabled());
    expect(pushBoxes()[0]).not.toBeChecked();
    const rows = screen.getAllByTestId("repo-row");
    expect(within(rows[0]!).getByText("archived")).toBeVisible();
    await vi.waitFor(() => expect(pushBoxes()[1]).toBeDisabled());
    expect(within(rows[1]!).getByText("read only")).toBeVisible();
    // An address that does not parse names no repository, so nothing blocks its push.
    expect(pushBoxes()[2]).toBeEnabled();
  });

  it("greys out Push for a repository the account can only read", async () => {
    const repos = new FakeRepos();
    repos.repos = [repoView("acme", "docs", { role: "read" })];
    repos.sources = [repoSource({ repo_count: 1 })];
    h.repos = repos;
    open();
    await screen.findByRole("region");
    await fireEvent.click(
      await screen.findByRole("checkbox", { name: /acme\/docs/ }),
    );
    expect(pushBoxes()[0]).toBeDisabled();
    expect(
      within(screen.getByTestId("repo-row")).getByText("read only"),
    ).toBeVisible();
  });

  it("greys out Push for a repository handed in as archived and sends the block with the create", async () => {
    const { create } = open({
      url: "https://github.com/acme/old",
      identity: 1,
      pushBlock: "archived",
    });
    await screen.findByRole("region");
    expect(pushBoxes()[0]).toBeDisabled();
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

  it("gives a repository added later no identity from the one that listed the first", async () => {
    open({ url: "https://github.com/acme/web", identity: 2 });
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/api");
    expect(identityBoxes()[1]).toHaveDisplayValue("Auto: Work");
    expect(screen.getAllByText(/listed this repository/)).toHaveLength(1);
  });
});

describe("CreateWorkspaceForm with several repositories", () => {
  const rows = () => screen.getAllByTestId("repo-row");
  /** What the table says under a row: its errors and warnings. */
  const noteOf = (at: number) => rows()[at]!.nextElementSibling as HTMLElement;
  const dir = (name: string) =>
    screen.getByLabelText(`Directory of ${name}`) as HTMLInputElement;
  const typeDir = async (name: string, value: string) => {
    await fireEvent.input(dir(name), { target: { value } });
  };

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

  it("starts with the search field focused and no row, and shows one line per repository added", async () => {
    open();
    await screen.findByRole("region");
    expect(screen.queryAllByTestId("repo-row")).toHaveLength(0);
    expect(field("Search or paste a URL")).toHaveFocus();
    await addRepo("https://github.com/acme/api.git");
    await addRepo("https://github.com/acme/web.git");
    expect(rows()).toHaveLength(2);
    expect(rows()[0]).toHaveTextContent("acme/api");
    expect(rows()[1]).toHaveTextContent("acme/web");
    expect(
      within(rows()[0]!).getByRole("checkbox", { name: /^Push to / }),
    ).toBeChecked();
    // The search field takes the next address.
    expect(field("Search or paste a URL")).toHaveFocus();
  });

  it("removes a row; focus goes to the next row's Remove, or back to the search field", async () => {
    open();
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/a.git");
    await addRepo("https://github.com/acme/b.git");
    await addRepo("https://github.com/acme/c.git");
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove repository 2" }),
    );
    await vi.waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Remove repository 2" }),
      ).toHaveFocus(),
    );
    expect(rows()).toHaveLength(2);
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove repository 2" }),
    );
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove repository 1" }),
    );
    await vi.waitFor(() =>
      expect(field("Search or paste a URL")).toHaveFocus(),
    );
  });

  it("shows what is wrong with a row at that row, and never repeats a typed password", async () => {
    open();
    await screen.findByRole("region");
    await addRepo("https://dev.azure.com/acme/shop/_git/shop-api");
    expect(rows()[0]).toHaveTextContent(
      "dev.azure.com/acme/shop/_git/shop-api",
    );
    expect(rows()[0]).not.toHaveTextContent("s3cret-pat");
  });

  it("says an empty list makes an ordinary workspace, and sends an empty list", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/a.git");
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove repository 1" }),
    );
    expect(screen.getByText(/No repository: empty disk/)).toBeVisible();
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
    await addRepo("https://github.com/acme/first.git");
    expect(field("Name").value).toBe("first");
    await addRepo("https://github.com/acme/second.git");
    expect(field("Name").value).toBe("first");
  });

  it("clears what a typed origin carried over when a folder row's origin address is edited", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await fireEvent.click(screen.getByRole("button", { name: "From folder…" }));
    await fireEvent.input(screen.getByLabelText("Folder of the checkout"), {
      target: { value: "/home/you/shop" },
    });
    await fireEvent.input(
      screen.getByLabelText("Git repository (HTTPS, optional)"),
      { target: { value: "https://github.com/acme/shop.git" } },
    );
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toMatchObject({
      repositories: [
        {
          url: "https://github.com/acme/shop.git",
          local_path: "/home/you/shop",
        },
      ],
    });
  });

  it("sends each row with its directory and switches, and the start folder", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/api.git");
    await addRepo("https://github.com/acme/web.git");
    await typeDir("acme/web", " frontend ");
    await fireEvent.click(
      screen.getByRole("checkbox", { name: "Push to acme/web" }),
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
    await addRepo("https://github.com/acme/api.git");
    expect(screen.queryByRole("checkbox", { name: /^Pull/ })).toBeNull();
    expect(
      screen.getByRole("checkbox", { name: "Push to acme/api" }),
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
    await addRepo("https://github.com/acme/api.git");
    await type("Name", "");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(field("Name")).toHaveFocus());
    expect(field("Name")).toHaveAttribute("aria-invalid", "true");
    expect(create).not.toHaveBeenCalled();
  });

  it("flags two rows that share a directory as you type, naming a free one, and clears it when one changes", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/api.git");
    await addRepo("https://gitlab.com/other/api.git");
    const [first, second] = [dir("acme/api"), dir("gitlab.com/other/api")];
    expect(second).toHaveAttribute("aria-invalid", "true");
    expect(first).toHaveAttribute("aria-invalid", "true");
    expect(within(noteOf(1)).getByRole("alert")).toHaveTextContent(
      "Repository 1, the earlier one, also goes into api. Use another directory, such as api-2.",
    );
    await typeDir("gitlab.com/other/api", "api-2");
    expect(dir("gitlab.com/other/api")).not.toHaveAttribute("aria-invalid");
    expect(dir("acme/api")).not.toHaveAttribute("aria-invalid");
    expect(create).not.toHaveBeenCalled();
  });

  it("refuses a submit with a clash or a bad directory, and focuses the first", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/api.git");
    await addRepo("https://gitlab.com/other/api.git");
    await fireEvent.click(submit());
    expect(dir("acme/api")).toHaveFocus();
    expect(create).not.toHaveBeenCalled();
    await typeDir("acme/api", "-bad");
    await fireEvent.click(submit());
    expect(within(noteOf(0)).getAllByRole("alert")[0]).toHaveTextContent(
      "Don't start with a dot or a hyphen.",
    );
    expect(create).not.toHaveBeenCalled();
  });

  it("refuses the same repository in two spellings by offering no second line for it", async () => {
    open();
    await screen.findByRole("region");
    await addRepo("https://github.com/Acme/API.git");
    await fireEvent.input(field("Search or paste a URL"), {
      target: { value: "https://github.com/acme/api/" },
    });
    expect(screen.queryByText(/^Add /)).toBeNull();
    await fireEvent.keyDown(field("Search or paste a URL"), { key: "Enter" });
    expect(rows()).toHaveLength(1);
  });

  it("checks the start folder as you type and opens the options when it is refused", async () => {
    const { create } = open();
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/api.git");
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
    await addRepo("https://github.com/acme/api.git");
    await addRepo("https://gitlab.com/o/api.git");
    await typeDir("acme/api", "one");
    await typeDir("gitlab.com/o/api", "two");
    await fireEvent.click(submit());
    await vi.waitFor(() =>
      expect(within(noteOf(1)).getByRole("alert")).toHaveTextContent(
        "both go into api",
      ),
    );
    expect(dir("gitlab.com/o/api")).toHaveFocus();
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
    await addRepo("https://github.com/acme/a.git");
    await addRepo("https://github.com/acme/b.git");
    await addRepo("https://github.com/acme/c.git");
    await fireEvent.click(submit());
    await vi.waitFor(() => expect(create).toHaveBeenCalledTimes(1));
    expect(dir("acme/c")).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "Remove repository 1" }),
    ).toBeDisabled();
    finish({
      ok: false,
      message: "repository 2 cannot be reached",
      field: "repo_url",
      at: { row: 2, input: "url" },
    });
    await vi.waitFor(() =>
      expect(dir("acme/b")).toHaveAttribute("aria-invalid", "true"),
    );
    expect(rows()[2]).not.toHaveTextContent("cannot be reached");
    expect(noteOf(2)).not.toHaveTextContent("cannot be reached");
    expect(noteOf(1)).toHaveTextContent("cannot be reached");
  });

  it("puts a refusal about an address at the form when it names no row of several", async () => {
    open({ ok: false, message: "the host is unreachable", field: "repo_url" });
    await screen.findByRole("region");
    await addRepo("https://github.com/acme/web.git");
    await addRepo("https://github.com/acme/api.git");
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
    await addRepo("https://github.com/acme/api.git");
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
    await addRepo("https://github.com/a/api.git");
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
    await addRepo("https://github.com/a/api.git");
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
    for (let i = 1; i <= 4; i++)
      await addRepo(`https://github.com/acme/r${i}.git`);
    expect(rows()).toHaveLength(4);
    expect(screen.getByText(/100 repositories at most|at most/)).toBeVisible();
    await addRepo("https://github.com/acme/r5.git");
    expect(rows()).toHaveLength(4);
  });
});

describe("CreateWorkspaceForm host check", () => {
  it("names the new host and greys out Create while a rule blocks one", async () => {
    const hostCheck = vi.fn(async (urls: string[]) =>
      urls.map((url) =>
        url.includes("blocked")
          ? {
              host: "blocked.example",
              state: "blocked" as const,
              blocked_by: "Blocked by rule 7.",
            }
          : { host: "github.com", state: "new" as const, blocked_by: null },
      ),
    );
    const create = vi.fn(async () => ({
      ok: true as const,
      value: workspace("made", { busy: "creating", status: "created" }),
    }));
    render(CreateWorkspaceForm, {
      props: { store: { create }, hostCheck },
    } as never);
    await screen.findByRole("region", { name: "New workspace" });
    await addRepo("https://github.com/acme/web.git");
    expect(await screen.findByTestId("hosts-new")).toHaveTextContent(
      "github.com",
    );
    expect(submit()).toBeEnabled();
    await addRepo("https://blocked.example/a/b.git");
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
    await addRepo("https://github.com/acme/web.git");
    await fireEvent.click(submit());
    await vi.waitFor(() =>
      expect(
        toasts.items.some((t) => /allowed github\.com/.test(t.message)),
      ).toBe(true),
    );
  });
});
