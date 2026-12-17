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

const url = vi.hoisted(() => ({ id: "w-web-shop" }));
vi.mock("$app/state", () => ({
  page: {
    get params() {
      return { id: url.id };
    },
  },
}));

const h = await vi.hoisted(async () => {
  const fake = await import("#lib/testing/fake-identities.ts");
  const ws = await import("#lib/testing/fake-workspaces.ts");
  const repos = await import("#lib/testing/fake-repos.ts");
  const lists = new repos.FakeRepos();
  lists.repos = [repos.repoView("acme", "billing", { identities: [1] })];
  lists.sources = [repos.repoSource({ repo_count: 1 })];
  return { api: new fake.FakeIdentities(), workspace: ws.workspace, lists };
});

vi.mock("#lib/stores/repos.svelte.ts", async (original) => {
  const mod = await original<typeof import("#lib/stores/repos.svelte.ts")>();
  return {
    ...mod,
    RepoLists: class extends mod.RepoLists {
      constructor() {
        super({ api: h.lists as never });
      }
    },
  };
});

// The checkouts section has its own tests (RepositoriesSection); here it reads nothing.
vi.mock("#lib/stores/checkouts.svelte.ts", async (original) => {
  const mod =
    await original<typeof import("#lib/stores/checkouts.svelte.ts")>();
  return {
    ...mod,
    CheckoutsStore: class extends mod.CheckoutsStore {
      override start() {
        return () => {};
      }
    },
  };
});

vi.mock("#lib/api/client.ts", () => ({ api: h.api }));
vi.mock("#lib/stores/identities.svelte.ts", async (original) => {
  const mod =
    await original<typeof import("#lib/stores/identities.svelte.ts")>();
  return {
    ...mod,
    identities: new mod.IdentitiesStore({
      api: h.api as never,
      pollMs: 60_000,
    }),
  };
});

import { identities } from "#lib/stores/identities.svelte.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { credential, identity, repoRow } from "#lib/testing/fake-identities.ts";
import { repoSource, repoView } from "#lib/testing/fake-repos.ts";
import Page from "./+page.svelte";

const { api, workspace } = h;

beforeEach(() => {
  url.id = "w-web-shop";
  workspaces.list = [
    workspace("web-shop"),
    workspace("docs", {
      repositories: [
        {
          entry: "e-Docs",
          url: "https://dev.azure.com/contoso/Platform/_git/Docs",
          directory: "Docs",
          branch: null,
        },
      ],
    }),
  ];
  api.identities = [
    identity(1, {
      label: "Work",
      credentials: [credential({ owners: ["acme"], rest: false })],
    }),
    identity(2, {
      label: "Personal",
      is_default: false,
      credentials: [credential({ rest: true })],
    }),
    identity(3, {
      label: "Clash",
      is_default: false,
      credentials: [credential({ owners: ["acme"], rest: false })],
    }),
  ];
  api.git = {
    "w-web-shop": {
      ids: [1],
      repos: [
        repoRow(7, { repo: "web-shop" }),
        repoRow(8, { repo: "design-tokens", push: false }),
      ],
      push: null,
      pull: null,
    },
    "w-docs": { ids: [], repos: [], push: false, pull: true },
  };
  vi.spyOn(workspaces, "refresh").mockResolvedValue();
  api.calls = [];
  api.bodies = [];
  api.down = false;
  api.refuse = null;
  identities.identities = [];
  identities.status = "loading";
  for (const t of [...toasts.items]) toasts.dismiss(t.id);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const lastToast = () => toasts.items.at(-1)?.message;
const table = () =>
  within(screen.getByRole("table", { name: "Repositories of web-shop" }));
const idList = () =>
  within(
    screen.getByRole("list", { name: "Identities of web-shop, in order" }),
  );

async function mount() {
  render(Page);
  await screen.findByRole("heading", { name: "Identities" });
  await screen.findByRole("table");
}

describe("identities on a workspace", () => {
  it("lists them in order with what each covers", async () => {
    await mount();
    expect(idList().getByRole("link", { name: "Work" })).toHaveAttribute(
      "href",
      "/identities/1",
    );
    expect(idList().getByText("github.com: acme")).toBeInTheDocument();
    expect(screen.queryByText(/No identity here covers/)).toBeNull();
  });

  it("adds an identity from those not on it, last", async () => {
    await mount();
    const select = screen.getByLabelText("Add an identity");
    await waitFor(() =>
      expect(within(select).getAllByRole("option")).toHaveLength(3),
    );
    await fireEvent.change(select, { target: { value: "2" } });
    await fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    await waitFor(() =>
      expect(idList().getAllByRole("listitem")).toHaveLength(2),
    );
    const again = screen.getByLabelText("Add an identity");
    expect(again).toHaveValue("");
    // Added identities leave the choices.
    expect(
      within(again).queryByRole("option", { name: "Personal" }),
    ).toBeNull();
  });

  it("asks for a choice, and shows the host's collision message", async () => {
    await mount();
    await fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Pick an identity to add.",
    );
    const select = screen.getByLabelText("Add an identity");
    await waitFor(() =>
      expect(within(select).getAllByRole("option")).toHaveLength(3),
    );
    await fireEvent.change(select, { target: { value: "3" } });
    await fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Work and Clash both cover github.com/acme; narrow one.",
    );
    expect(idList().getAllByRole("listitem")).toHaveLength(1);
  });

  it("moves, removes and keeps focus on a button that still works", async () => {
    api.git["w-web-shop"]!.ids = [1, 2];
    await mount();
    const work = () => idList().getAllByRole("listitem")[0]!;
    expect(
      within(work()).getByRole("button", { name: "Move Work up" }),
    ).toBeDisabled();
    const down = within(work()).getByRole("button", { name: "Move Work down" });
    down.focus();
    await fireEvent.click(down);
    await waitFor(() =>
      expect(
        idList()
          .getAllByRole("listitem")
          .map((li) => li.getAttribute("data-identity-id")),
      ).toEqual(["2", "1"]),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Move Work up" }),
      ).toHaveFocus(),
    );
    // Up again, from the second place.
    await fireEvent.click(screen.getByRole("button", { name: "Move Work up" }));
    await waitFor(() =>
      expect(
        idList()
          .getAllByRole("listitem")
          .map((li) => li.getAttribute("data-identity-id")),
      ).toEqual(["1", "2"]),
    );
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove Personal from web-shop" }),
    );
    await waitFor(() =>
      expect(idList().getAllByRole("listitem")).toHaveLength(1),
    );
  });

  it("shows what went wrong when a move or a removal is refused", async () => {
    await mount();
    api.refuse = { status: 404, message: "no such identity" };
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove Work from web-shop" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "No such identity.",
    );
    api.git["w-web-shop"]!.ids = [1, 2];
    await fireEvent.click(screen.getByRole("button", { name: "Add identity" }));
    api.refuse = { status: 422, message: "an identity is listed twice" };
    await fireEvent.click(
      screen.getByRole("button", { name: "Move Work down" }),
    );
  });

  it("warns when no identity covers the workspace's own repository", async () => {
    url.id = "w-docs";
    render(Page);
    expect(
      await screen.findByText(/No identity here covers dev.azure.com\/contoso/),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/No identity is on this workspace/),
    ).toBeInTheDocument();
  });

  it("warns once for each listed repository no identity covers, and names it", async () => {
    workspaces.list = [
      workspace("many", {
        repositories: [
          {
            entry: "e-api",
            url: "https://github.com/acme/api.git",
            directory: "api",
            branch: null,
          },
          {
            entry: "e-Docs",
            url: "https://dev.azure.com/contoso/Platform/_git/Docs",
            directory: "Docs",
            branch: null,
          },
          {
            entry: "e-tools",
            url: "https://gitlab.example.org/team/tools.git",
            directory: "tools",
            branch: null,
          },
        ],
      }),
    ];
    api.git["w-many"] = { ids: [1], repos: [], push: true, pull: false };
    url.id = "w-many";
    render(Page);
    const lines = await screen.findAllByText(/No identity here covers/);
    expect(lines.map((l) => l.textContent?.replace(/\s+/g, " "))).toEqual([
      expect.stringContaining(
        "dev.azure.com/contoso, so a private clone or push of Docs fails",
      ),
      expect.stringContaining(
        "gitlab.example.org/team, so a private clone or push of tools fails",
      ),
    ]);
  });

  it("says when a listed address could not be read, so nothing was listed or chosen", async () => {
    workspaces.list = [
      workspace("odd", {
        repositories: [
          {
            entry: "e-c",
            url: "https://github.com/a/b/c",
            directory: "c",
            branch: null,
          },
        ],
      }),
    ];
    api.git["w-odd"] = { ids: [], repos: [], push: true, pull: false };
    url.id = "w-odd";
    render(Page);
    expect(
      await screen.findByText(/couldn't read the address of c/),
    ).toHaveTextContent("listed no repository and chose no identity");
    expect(
      screen.getByText(/not a repository address Puddle can read/),
    ).toBeInTheDocument();
    // Adding something makes the line go away: it only describes an empty start.
    api.git["w-odd"]!.repos = [repoRow(1)];
    cleanup();
    render(Page);
    await screen.findByRole("table");
    expect(screen.queryByText(/couldn't read the address of c/)).toBeNull();
  });

  it("says one line and offers one button when no identity exists, with no dead controls", async () => {
    api.identities = [];
    identities.identities = [];
    await mount();
    expect(screen.getByText(/No identities yet/)).toBeInTheDocument();
    expect(
      screen.getByRole("link", { name: "Create an identity" }),
    ).toHaveAttribute("href", "/identities");
    expect(screen.queryByLabelText("Add an identity")).toBeNull();
    expect(screen.queryByRole("button", { name: "Add identity" })).toBeNull();
    expect(screen.queryByText("Make an identity")).toBeNull();
  });

  it("does not warn about uncovered repositories while no identity exists to cover them", async () => {
    api.identities = [];
    identities.identities = [];
    url.id = "w-docs";
    render(Page);
    await screen.findByText(/No identities yet/);
    expect(screen.queryByText(/No identity here covers/)).toBeNull();
  });

  it("hides the dropdown when every identity is already on the workspace", async () => {
    api.identities = [identity(1)];
    api.git["w-web-shop"]!.ids = [1];
    identities.identities = [];
    await mount();
    await waitFor(() =>
      expect(screen.queryByLabelText("Add an identity")).toBeNull(),
    );
    expect(idList().getAllByRole("listitem")).toHaveLength(1);
  });
});

describe("the repository table", () => {
  it("shows a Pull and a Push box per repository and says what each switch means", async () => {
    await mount();
    expect(
      table().getByRole("checkbox", { name: "Push github.com/acme/web-shop" }),
    ).toBeChecked();
    expect(
      table().getByRole("checkbox", {
        name: "Push github.com/acme/design-tokens",
      }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("switch", { name: "Only push to allowed repositories" }),
    ).toBeChecked();
    expect(
      screen.getByRole("switch", {
        name: "Only pull from allowed repositories",
      }),
    ).not.toBeChecked();
    expect(screen.queryByText(/Off: fetch from any repository/)).toBeNull();
    expect(screen.queryByText(/Git pushes only/)).toBeNull();
    expect(
      screen.getByRole("button", {
        name: "About Only push to allowed repositories",
      }),
    ).toBeInTheDocument();
  });

  it("keeps the identity order and the API caveat behind an (i)", async () => {
    await mount();
    for (const [about, note] of [
      [
        "the order of identities",
        "When several identities cover a repository's owner, the first one signs its requests and is the commit author.",
      ],
      [
        "Only push to allowed repositories",
        "It checks Git pushes only: a token in the workspace can still change a repository through the GitHub API.",
      ],
    ] as const) {
      expect(screen.queryByText(note)).toBeNull();
      await fireEvent.click(
        screen.getByRole("button", { name: `About ${about}` }),
      );
      expect(
        await screen.findByRole("dialog", { name: `About ${about}` }),
      ).toHaveTextContent(note);
      await fireEvent.keyDown(
        screen.getByRole("dialog", { name: `About ${about}` }),
        { key: "Escape" },
      );
      await waitFor(() => expect(screen.queryByText(note)).toBeNull());
    }
  });

  it("changes a toggle at once, and puts it back when the change is refused", async () => {
    await mount();
    const pull = table().getByRole("checkbox", {
      name: "Pull github.com/acme/design-tokens",
    });
    await fireEvent.click(pull);
    await waitFor(() =>
      expect(api.git["w-web-shop"]!.repos[1]!.pull).toBe(false),
    );
    api.refuse = { status: 404, message: "no such repository" };
    const push = table().getByRole("checkbox", {
      name: "Push github.com/acme/design-tokens",
    });
    await fireEvent.click(push);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "No such repository.",
    );
    expect(push).not.toBeChecked();
  });

  it("flips each switch, and keeps it where it was when refused", async () => {
    await mount();
    await fireEvent.click(
      screen.getByRole("switch", {
        name: "Only pull from allowed repositories",
      }),
    );
    await waitFor(() => expect(api.git["w-web-shop"]!.pull).toBe(true));
    expect(
      await screen.findByRole("switch", {
        name: "Only pull from allowed repositories",
      }),
    ).toBeChecked();
    await fireEvent.click(
      screen.getByRole("switch", { name: "Only push to allowed repositories" }),
    );
    await waitFor(() => expect(api.git["w-web-shop"]!.push).toBe(false));
    expect(
      screen.getByRole("switch", { name: "Only push to allowed repositories" }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("button", {
        name: "About Only push to allowed repositories",
      }),
    ).toBeInTheDocument();
    api.refuse = { status: 500, message: "no" };
    const pull = screen.getByRole("switch", {
      name: "Only pull from allowed repositories",
    });
    await fireEvent.click(pull);
    expect(await screen.findByRole("alert")).toHaveTextContent("No.");
    expect(pull).toBeChecked();
  });

  it("says which switches follow the default and sends one back to it", async () => {
    await mount();
    expect(
      screen.queryByRole("button", { name: /Use the default again/ }),
    ).toBeNull();

    await fireEvent.click(
      screen.getByRole("switch", {
        name: "Only pull from allowed repositories",
      }),
    );
    const again = await screen.findByRole("button", {
      name: "Use the default again for Only pull from allowed repositories",
    });
    expect(
      screen.getAllByRole("button", { name: /Use the default again/ }),
    ).toHaveLength(1);
    api.gitDefaults = { only_push_listed: true, only_pull_listed: false };

    api.refuse = { status: 500, message: "no" };
    await fireEvent.click(again);
    expect(await screen.findByRole("alert")).toHaveTextContent("No.");
    expect(api.git["w-web-shop"]!.pull).toBe(true);

    await fireEvent.click(again);
    await waitFor(() => expect(api.git["w-web-shop"]!.pull).toBeNull());
    expect(api.bodies.at(-1)).toEqual({ use_default_pull: true });
    expect(
      screen.getByRole("switch", {
        name: "Only pull from allowed repositories",
      }),
    ).not.toBeChecked();
    expect(
      screen.queryByRole("button", {
        name: /Use the default again for Only pull/,
      }),
    ).toBeNull();

    await fireEvent.click(
      screen.getByRole("switch", { name: "Only push to allowed repositories" }),
    );
    await fireEvent.click(
      await screen.findByRole("button", {
        name: "Use the default again for Only push to allowed repositories",
      }),
    );
    await waitFor(() => expect(api.git["w-web-shop"]!.push).toBeNull());
    expect(api.bodies.at(-1)).toEqual({ use_default_push: true });
  });

  it("removes a row, says so and puts focus on the heading", async () => {
    await mount();
    await fireEvent.click(
      table().getByRole("button", {
        name: "Remove github.com/acme/design-tokens from the list",
      }),
    );
    await waitFor(() =>
      expect(lastToast()).toBe(
        "Removed github.com/acme/design-tokens from the list.",
      ),
    );
    expect(table().queryByText("github.com/acme/design-tokens")).toBeNull();
    await waitFor(() =>
      expect(
        screen.getByRole("heading", { name: "Allowed repositories" }),
      ).toHaveFocus(),
    );
    api.refuse = { status: 500, message: "x" };
    await fireEvent.click(
      table().getByRole("button", {
        name: /Remove github.com\/acme\/web-shop/,
      }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Puddle couldn't remove the repository.",
    );
  });

  it("says an empty table is empty", async () => {
    api.git["w-web-shop"]!.repos = [];
    render(Page);
    expect(await screen.findByText("No repositories.")).toBeInTheDocument();
  });
});

describe("adding a repository", () => {
  const url_ = () => screen.getByLabelText("Add a repository");
  const add = () =>
    fireEvent.click(screen.getByRole("button", { name: "Allow repository" }));
  const listOnly = () =>
    fireEvent.click(screen.getByLabelText("Clone immediately"));

  it("clones and lists the repository an address names, with the boxes chosen", async () => {
    await mount();
    expect(screen.getByLabelText("Clone immediately")).toBeChecked();
    await fireEvent.input(url_(), {
      target: { value: "https://github.com/Acme/Billing.git" },
    });
    await fireEvent.click(screen.getByLabelText("Push"));
    await add();
    await waitFor(() =>
      expect(lastToast()).toBe("Cloning github.com/acme/billing."),
    );
    expect(api.bodies.at(-1)).toEqual({
      kind: "clone",
      url: "https://github.com/Acme/Billing.git",
      pull: true,
      push: false,
    });
    expect(workspaces.refresh).toHaveBeenCalled();
    expect(url_()).toHaveValue("");
    expect(table().getByText("github.com/acme/billing")).toBeInTheDocument();
  });

  it("takes owner/repo as a GitHub repository, as the create form does", async () => {
    await mount();
    await fireEvent.input(url_(), { target: { value: "Acme/Billing" } });
    expect(url_()).toHaveAccessibleDescription(
      "Will clone https://github.com/Acme/Billing",
    );
    await add();
    await waitFor(() =>
      expect(lastToast()).toBe("Cloning github.com/acme/billing."),
    );
    expect(api.bodies.at(-1)).toMatchObject({
      kind: "clone",
      url: "https://github.com/Acme/Billing",
    });
  });

  it("only lists the repository when Clone immediately is off", async () => {
    await mount();
    await listOnly();
    await fireEvent.input(url_(), {
      target: { value: "https://github.com/Acme/Billing.git" },
    });
    await fireEvent.click(screen.getByLabelText("Push"));
    await add();
    await waitFor(() =>
      expect(lastToast()).toBe("Listed github.com/acme/billing."),
    );
    expect(api.bodies.at(-1)).toEqual({
      host: "github.com",
      owner: "acme",
      repo: "billing",
      pull: true,
      push: false,
    });
    expect(api.calls).not.toContain("POST /api/workspaces/{id}/repositories");
    expect(url_()).toHaveValue("");
    expect(table().getByText("github.com/acme/billing")).toBeInTheDocument();
  });

  it("lists an SSH address as the repository it names", async () => {
    await mount();
    const hint = "HTTPS URL, owner/repo (GitHub) or an SSH address.";
    expect(screen.getByText(hint)).toBeInTheDocument();
    expect(url_()).toHaveAccessibleDescription(hint);
    await listOnly();
    await fireEvent.input(url_(), {
      target: { value: "git@github.com:Acme/Billing.git" },
    });
    await add();
    await waitFor(() =>
      expect(lastToast()).toBe("Listed github.com/acme/billing."),
    );
    expect(api.bodies.at(-1)).toEqual({
      host: "github.com",
      owner: "acme",
      repo: "billing",
      pull: true,
      push: true,
    });
    expect(table().getByText("github.com/acme/billing")).toBeInTheDocument();
  });

  it("checks the address with the create form's words before it asks", async () => {
    await mount();
    await add();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Enter the repository's address",
    );
    expect(url_()).toHaveFocus();
    await fireEvent.input(url_(), {
      target: { value: "git@example.com:acme/x.git" },
    });
    await add();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Puddle reads SSH addresses of GitHub, GitLab, Bitbucket and Azure DevOps",
    );
    await fireEvent.input(url_(), {
      target: { value: "https://github.com/acme" },
    });
    await add();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "not a repository address Puddle can read",
    );
    expect(api.calls).not.toContain("POST /api/workspaces/{id}/git/repos");
    expect(api.calls).not.toContain("POST /api/workspaces/{id}/repositories");
  });

  it("shows the host's refusal at the field, for a clone and for a listing", async () => {
    await mount();
    await fireEvent.input(url_(), {
      target: { value: "https://github.com/acme/web-shop" },
    });
    await add();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "That repository is already on the list.",
    );
    expect(url_()).toHaveFocus();
    await listOnly();
    await add();
    await waitFor(() =>
      expect(screen.getByRole("alert")).toHaveTextContent(
        "That repository is already listed.",
      ),
    );
  });

  it("greys out Push with the reason for an archived repository and clones without push", async () => {
    const before = h.lists.repos;
    h.lists.repos = [repoView("acme", "old", { archived: true })];
    await mount();
    await fireEvent.click(
      await screen.findByRole("checkbox", { name: /acme\/old/ }),
    );
    const push = screen.getByLabelText("Push");
    expect(push).toBeDisabled();
    expect(push).not.toBeChecked();
    expect(
      screen.getByText("Archived on its Git host: read-only."),
    ).toBeInTheDocument();
    await add();
    await waitFor(() =>
      expect(api.bodies.at(-1)).toMatchObject({
        push: false,
        push_block: "archived",
      }),
    );
    await waitFor(() => expect(screen.getByLabelText("Push")).toBeEnabled());
    expect(screen.getByLabelText("Push")).toBeChecked();
    h.lists.repos = before;
  });

  it("names the sign-in of a list that failed, under the open list of repositories", async () => {
    const before = h.lists.sources;
    h.lists.sources = [
      repoSource({
        identity_id: 1,
        state: "failed",
        problem: {
          code: "token_rejected",
          message: "The token was rejected.",
          needs_sign_in: false,
        },
      }),
    ];
    await mount();
    expect(await screen.findByText("The token was rejected.")).toBeVisible();
    expect(screen.getByText(/on github\.com/)).toBeVisible();
    h.lists.sources = before;
  });

  it("fills the address from a pasted URL, and empties it when the picked line is unchecked", async () => {
    await mount();
    const search = screen.getByLabelText("Search or paste a URL");
    await fireEvent.input(search, {
      target: { value: "https://github.com/acme/keys" },
    });
    await fireEvent.keyDown(search, { key: "Enter" });
    expect(url_()).toHaveValue("https://github.com/acme/keys");
    const line = await screen.findByRole("checkbox", { name: /acme\/billing/ });
    await fireEvent.click(line);
    expect(url_()).toHaveValue("https://github.com/acme/billing");
    await fireEvent.click(line);
    expect(url_()).toHaveValue("");
  });

  it("fills the address from the repository picked in the search", async () => {
    await mount();
    await fireEvent.input(url_(), { target: { value: "nonsense" } });
    await add();
    expect(screen.getByRole("alert")).toBeInTheDocument();
    await fireEvent.click(
      await screen.findByRole("checkbox", { name: /acme\/billing/ }),
    );
    expect(url_()).toHaveValue("https://github.com/acme/billing");
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("rows with a push block", () => {
  it("greys out Push on an archived or read-only row, with the reason", async () => {
    api.git["w-web-shop"]!.repos.push(
      repoRow(9, { repo: "legacy-site", push: false, push_block: "archived" }),
      repoRow(10, { repo: "vendor", push: false, push_block: "read" }),
    );
    await mount();
    const push = (name: string) =>
      table().getByLabelText(`Push github.com/${name}`);
    expect(push("acme/legacy-site")).toBeDisabled();
    expect(push("acme/vendor")).toBeDisabled();
    expect(push("acme/web-shop")).toBeEnabled();
    expect(push("acme/design-tokens")).toBeEnabled();
    expect(
      table().getByText("Archived on its Git host: read-only."),
    ).toBeInTheDocument();
    expect(
      table().getByText("Your account can only read it."),
    ).toBeInTheDocument();
    expect(push("acme/legacy-site")).toHaveAccessibleDescription(
      "Archived on its Git host: read-only.",
    );
  });
});

describe("the page itself", () => {
  it("says it is loading, and when it cannot be read", async () => {
    api.down = true;
    render(Page);
    expect(screen.getByText(/Loading Git settings/)).toBeInTheDocument();
    expect(
      await screen.findByText(/Couldn't read the Git settings yet/),
    ).toBeInTheDocument();
  });

  it("leaves the desktop VS Code trust line to the action that opens SSH", async () => {
    await mount();
    expect(screen.queryByText(/Credentials never enter/)).toBeNull();
  });
});
