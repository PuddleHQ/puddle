// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  credential,
  ghSource,
  identity,
} from "#lib/testing/fake-identities.ts";
import { FakeRepos, repoSource, repoView } from "#lib/testing/fake-repos.ts";
import type { AddRepository } from "#lib/stores/checkouts.svelte.ts";
import AddRepositoryDialog from "./AddRepositoryDialog.svelte";

const h = vi.hoisted(() => ({ repos: undefined as unknown }));

vi.mock("#lib/stores/repos.svelte.ts", async (original) => {
  const mod = await original<typeof import("#lib/stores/repos.svelte.ts")>();
  return {
    ...mod,
    RepoLists: class extends mod.RepoLists {
      constructor() {
        super({ api: h.repos as never });
      }
    },
  };
});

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

beforeEach(() => {
  const repos = new FakeRepos();
  repos.repos = [repoView("acme", "web", { identities: [1] })];
  repos.sources = [repoSource({ repo_count: 1 })];
  h.repos = repos;
});
afterEach(cleanup);

function open(
  over: {
    entries?: { url: string; directory: string }[];
    onDisk?: string[];
    identities?: (typeof work)[];
  } = {},
  result: string | null = null,
) {
  const onSubmit = vi.fn(async (_body: AddRepository) => result);
  render(AddRepositoryDialog, {
    props: {
      open: true,
      entries: over.entries ?? [],
      onDisk: over.onDisk ?? [],
      identities: {
        identities: over.identities ?? [work, personal],
        ensureLoaded: async () => {},
      },
      onSubmit,
    },
  } as never);
  return onSubmit;
}

const field = (label: string) =>
  screen.getByLabelText(label) as HTMLInputElement;
const type = (label: string, value: string) =>
  fireEvent.input(field(label), { target: { value } });
/** Types an address into the search field and presses Enter: the line "Add <address>" is taken. */
async function addAddress(value: string) {
  await type("Search or paste a URL", value);
  await fireEvent.keyDown(field("Search or paste a URL"), { key: "Enter" });
}
const clone = () => screen.getByRole("button", { name: "Clone" });

describe("the Add repository dialog", () => {
  it("takes the address, shows the directory it follows, and sends a clone", async () => {
    const onSubmit = open();
    await screen.findByRole("dialog");
    await addAddress("https://github.com/acme/web.git");
    expect(field("Directory of acme/web").placeholder).toBe("web");
    await fireEvent.click(clone());
    await vi.waitFor(() => expect(onSubmit).toHaveBeenCalled());
    expect(onSubmit.mock.calls[0]?.[0]).toMatchObject({
      kind: "clone",
      url: "https://github.com/acme/web.git",
      pull: true,
      push: true,
    });
  });

  it("reads owner/repo as a GitHub address and sends that", async () => {
    const onSubmit = open();
    await screen.findByRole("dialog");
    await addAddress("sharkdp/fd");
    expect(field("Directory of sharkdp/fd").placeholder).toBe("fd");
    await fireEvent.click(clone());
    await vi.waitFor(() => expect(onSubmit).toHaveBeenCalled());
    expect(onSubmit.mock.calls[0]?.[0]).toMatchObject({
      url: "https://github.com/sharkdp/fd",
    });
  });

  it("refuses an address with credentials at the keystroke, before Clone", async () => {
    const onSubmit = open();
    await screen.findByRole("dialog");
    await type("Search or paste a URL", "user:pw@github.com/acme/web");
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Remove the user name and password from the URL; Puddle supplies credentials itself.",
    );
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("sends a typed directory, a chosen identity and cleared boxes", async () => {
    const onSubmit = open();
    await screen.findByRole("dialog");
    await addAddress("https://github.com/acme/web.git");
    await type("Directory of acme/web", "site");
    await fireEvent.change(field("Git identity of acme/web"), {
      target: { value: "2" },
    });
    await fireEvent.click(screen.getByRole("checkbox", { name: "Pull" }));
    await fireEvent.click(
      screen.getByRole("checkbox", { name: "Push to acme/web" }),
    );
    await fireEvent.click(clone());
    await vi.waitFor(() => expect(onSubmit).toHaveBeenCalled());
    expect(onSubmit.mock.calls[0]?.[0]).toMatchObject({
      directory: "site",
      identity_id: 2,
      pull: false,
      push: false,
    });
  });

  it("takes the repository and the identity that listed it from the picker", async () => {
    open();
    await screen.findByRole("dialog");
    await fireEvent.click(
      await screen.findByRole("checkbox", { name: /acme\/web/ }),
    );
    await vi.waitFor(() =>
      expect(field("Directory of acme/web")).toHaveFocus(),
    );
    expect(
      screen.getByRole("option", { name: /Work \(listed this repository\)/ }),
    ).toBeInTheDocument();
  });

  it("says which identity the address will get, as the create form does", async () => {
    open();
    await screen.findByRole("dialog");
    await addAddress("https://github.com/acme/web");
    expect(
      screen.getByRole("option", { name: "Auto: Work" }),
    ).toBeInTheDocument();
  });

  it("turns Push off and sends the block for an archived repository picked from the list", async () => {
    const repos = h.repos as FakeRepos;
    repos.repos = [
      repoView("acme", "old", { identities: [1], archived: true }),
    ];
    const onSubmit = open();
    await screen.findByRole("dialog");
    await fireEvent.click(
      await screen.findByRole("checkbox", { name: /acme\/old/ }),
    );
    expect(
      await screen.findByRole("checkbox", { name: "Push to acme/old" }),
    ).toBeDisabled();
    await fireEvent.click(clone());
    await vi.waitFor(() => expect(onSubmit).toHaveBeenCalled());
    expect(onSubmit.mock.calls[0]?.[0]).toMatchObject({
      push: false,
      push_block: "archived",
    });
  });

  it("refuses the same repository and a taken directory, and sends nothing", async () => {
    const onSubmit = open({
      entries: [{ url: "https://github.com/acme/api.git", directory: "api" }],
      onDisk: ["web"],
    });
    await screen.findByRole("dialog");
    await addAddress("https://github.com/acme/api");
    await fireEvent.click(clone());
    expect(
      await screen.findByText(/already on the list, as api/),
    ).toBeInTheDocument();
    await addAddress("https://github.com/acme/web.git");
    await fireEvent.click(clone());
    expect(
      await screen.findByText(/web already exists in the workspace/),
    ).toBeInTheDocument();
    await fireEvent.click(clone());
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("shows the service's refusal and keeps the dialog open", async () => {
    open({}, "The directory is taken.");
    await screen.findByRole("dialog");
    await addAddress("https://github.com/acme/web.git");
    await fireEvent.click(clone());
    expect(
      await screen.findByText("The directory is taken."),
    ).toBeInTheDocument();
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    await type("Directory of acme/web", "other");
    expect(screen.queryByText("The directory is taken.")).toBeNull();
  });

  it("drops a refusal that answers after the dialog was closed and opened again", async () => {
    let answer: (refusal: string | null) => void = () => {};
    const onSubmit = vi.fn(
      (_body: AddRepository) =>
        new Promise<string | null>((resolve) => (answer = resolve)),
    );
    const { rerender } = render(AddRepositoryDialog, {
      props: {
        open: true,
        entries: [],
        onDisk: [],
        identities: { identities: [work], ensureLoaded: async () => {} },
        onSubmit,
      },
    } as never);
    await screen.findByRole("dialog");
    await addAddress("https://github.com/acme/web.git");
    await fireEvent.click(clone());
    await vi.waitFor(() => expect(onSubmit).toHaveBeenCalled());
    await rerender({ open: false });
    await rerender({ open: true });
    answer("The first clone was refused.");
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByText("The first clone was refused.")).toBeNull();
    expect(clone()).toBeEnabled();
  });

  it("says what is wrong when the address or the directory is empty or malformed", async () => {
    const onSubmit = open();
    await screen.findByRole("dialog");
    await fireEvent.click(clone());
    expect(
      await screen.findByText(
        "Enter the repository's address, such as owner/repo or https://github.com/owner/repo.",
      ),
    ).toBeInTheDocument();
    await addAddress("https://github.com/acme/web.git");
    await type("Directory of acme/web", ".hidden");
    expect(
      await screen.findByText("Don't start with a dot or a hyphen."),
    ).toBeInTheDocument();
    await fireEvent.click(clone());
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("lists every identity as another one when none covers the address", async () => {
    open();
    await screen.findByRole("dialog");
    await addAddress("https://example.org/acme/web.git");
    const other = screen.getByRole("group", { name: "Other identities" });
    expect(
      Array.from(other.querySelectorAll("option")).map((o) => o.textContent),
    ).toEqual(["Work", "Personal"]);
  });

  it("lists the identities that do not cover the address apart from those that do", async () => {
    const gitlab = identity(3, {
      label: "GitLab",
      is_default: false,
      credentials: [credential({ host: "gitlab.com" })],
    });
    open({ identities: [work, personal, gitlab] });
    await screen.findByRole("dialog");
    await addAddress("https://github.com/acme/web.git");
    const labels = (group: string) =>
      Array.from(
        screen.getByRole("group", { name: group }).querySelectorAll("option"),
      ).map((o) => o.textContent);
    expect(labels("Cover this repository")).toEqual(["Work", "Personal"]);
    expect(labels("Other identities")).toEqual(["GitLab"]);
  });

  it("takes the repository out again with Remove and by unchecking its line", async () => {
    open();
    await screen.findByRole("dialog");
    await addAddress("https://github.com/acme/api.git");
    await fireEvent.click(
      screen.getByRole("button", { name: "Remove repository 1" }),
    );
    expect(screen.queryByLabelText("Directory of acme/api")).toBeNull();
    const line = await screen.findByRole("checkbox", { name: /acme\/web/ });
    await fireEvent.click(line);
    await screen.findByLabelText("Directory of acme/web");
    await fireEvent.click(line);
    expect(screen.queryByLabelText("Directory of acme/web")).toBeNull();
  });

  it("closes without cloning when the user cancels", async () => {
    const onSubmit = open();
    await screen.findByRole("dialog");
    await fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(onSubmit).not.toHaveBeenCalled();
  });
});

describe("AddRepositoryDialog host check", () => {
  it("names the host it will allow and greys out Clone when a rule blocks it", async () => {
    const hostCheck = vi.fn(async (urls: string[]) => [
      urls[0]?.includes("blocked")
        ? {
            host: "blocked.example",
            state: "blocked" as const,
            blocked_by: "blocked.example is blocked by a deny rule (7).",
          }
        : { host: "github.com", state: "new" as const, blocked_by: null },
    ]);
    render(AddRepositoryDialog, {
      props: {
        open: true,
        entries: [],
        onDisk: [],
        identities: { identities: [work], ensureLoaded: async () => {} },
        onSubmit: async () => null,
        hostCheck,
      },
    } as never);
    await addAddress("https://github.com/acme/web.git");
    expect(await screen.findByTestId("hosts-new")).toHaveTextContent(
      "github.com",
    );
    expect(screen.getByRole("button", { name: "Clone" })).toBeEnabled();
    await addAddress("https://blocked.example/a/b.git");
    expect(await screen.findByTestId("hosts-blocked")).toHaveTextContent(
      "deny rule (7)",
    );
    expect(screen.getByRole("button", { name: "Clone" })).toBeDisabled();
  });
});
