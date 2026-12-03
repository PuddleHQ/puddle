// SPDX-License-Identifier: AGPL-3.0-or-later
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  credential,
  FakeIdentities,
  identity,
  repoRow,
} from "#lib/testing/fake-identities.ts";
import { FakeSource } from "#lib/testing/fake-inbox.ts";
import { WorkspaceGitStore } from "./workspace-git.svelte.ts";
import { settle } from "#lib/testing/settle.ts";
import { expectQuietReload } from "#lib/testing/quiet-reload.ts";
import { stubApi } from "#lib/testing/stub-api.ts";

let api: FakeIdentities;
let source: FakeSource;

const refresh = vi.fn(async () => {});
const make = () => new WorkspaceGitStore(stubApi(api), source, refresh);

beforeEach(() => {
  api = new FakeIdentities();
  source = new FakeSource();
  api.identities = [
    identity(1, {
      label: "Work",
      credentials: [credential({ owners: ["acme"], rest: false })],
    }),
    identity(2, {
      label: "Personal",
      credentials: [credential({ rest: true })],
    }),
    identity(3, {
      label: "Other",
      credentials: [credential({ owners: ["acme"], rest: false })],
    }),
  ];
  api.git["web"] = { ids: [1], repos: [repoRow(7)], push: true, pull: false };
});

describe("a change that answers after a switch to another workspace", () => {
  it("does not put the first workspace's answer on the second", async () => {
    api.git["shop"] = { ids: [2], repos: [], push: null, pull: null };
    const store = make();
    await store.load("web");
    const real = api.PUT;
    let release: () => void = () => {};
    const gate = new Promise<void>((done) => (release = done));
    api.PUT = (async (...args: Parameters<typeof real>) => {
      const answer = await real(...args);
      await gate;
      return answer;
    }) as typeof real;
    const slow = store.setIdentities([1, 2]);
    await store.load("shop");
    expect(store.git?.identities.map((i) => i.id)).toEqual([2]);
    release();
    await slow;
    expect(store.git?.identities.map((i) => i.id)).toEqual([2]);
  });
});

describe("two quick moves of the identity order", () => {
  it("builds the second order from the answer to the first", async () => {
    api.git["web"] = { ids: [1, 2, 3], repos: [], push: null, pull: null };
    api.identities[2] = identity(3, {
      label: "Other",
      credentials: [credential({ owners: ["beta"], rest: false })],
    });
    const store = make();
    await store.load("web");
    const real = api.PUT;
    const releases: (() => void)[] = [];
    api.PUT = (async (...args: Parameters<typeof real>) => {
      await new Promise<void>((done) => releases.push(done));
      return real(...args);
    }) as typeof real;
    const first = store.moveIdentity(1, 1);
    const second = store.moveIdentity(3, -1);
    // The second write waits for the first answer.
    await vi.waitFor(() => expect(releases).toHaveLength(1));
    releases[0]!();
    await vi.waitFor(() => expect(releases).toHaveLength(2));
    releases[1]!();
    expect([(await first).ok, (await second).ok]).toEqual([true, true]);
    expect(api.git["web"]!.ids).toEqual([2, 3, 1]);
    expect(store.git?.identities.map((i) => i.id)).toEqual([2, 3, 1]);
  });
});

describe("reading", () => {
  it("loads a workspace's identities, table and switches", async () => {
    const store = make();
    await store.load("web");
    expect(store.status).toBe("ready");
    expect(store.git?.identities.map((i) => i.label)).toEqual(["Work"]);
    expect(store.git?.repos.map((r) => r.id)).toEqual([7]);
    expect(store.git?.only_push_listed).toBe(true);
  });

  it("fails the first read and keeps the page on a quiet one", async () => {
    const store = make();
    api.down = true;
    await store.load("web");
    expect(store.status).toBe("failed");
    api.down = false;
    await store.load("web");
    api.down = true;
    await store.load("web", true);
    expect(store.status).toBe("ready");
    const refused = make();
    const real = api.GET;
    api.GET = (async () => ({
      response: { status: 500 } as Response,
    })) as never;
    await refused.load("web");
    expect(refused.status).toBe("failed");
    await refused.load("web", true);
    expect(refused.status).toBe("failed");
    api.GET = real;
  });

  it("never lets a slow answer overwrite a newer one", async () => {
    const store = make();
    const real = api.GET;
    let release: (() => void) | undefined;
    api.GET = (async (path: string, init: never) => {
      const first = release === undefined;
      if (first) await new Promise<void>((resolve) => (release = resolve));
      return real(path, init);
    }) as never;
    const slow = store.load("web");
    api.git["web"]!.push = false;
    await store.load("web", true);
    release?.();
    await slow;
    expect(store.git?.only_push_listed).toBe(false);
  });

  it("follows the workspace's own changes and any identity change, and stops", async () => {
    const store = make();
    const stop = store.start("web");
    await vi.waitFor(() => expect(store.status).toBe("ready"));
    api.git["web"]!.push = false;
    source.emit({ type: "workspace_git_changed", workspace: "other" });
    await settle();
    expect(store.git?.only_push_listed).toBe(true);
    source.emit({ type: "workspace_git_changed", workspace: "web" });
    await vi.waitFor(() => expect(store.git?.only_push_listed).toBe(false));
    api.git["web"]!.push = true;
    source.emit({ type: "identities_changed" });
    await vi.waitFor(() => expect(store.git?.only_push_listed).toBe(true));
    api.git["web"]!.push = false;
    source.resync();
    await vi.waitFor(() => expect(store.git?.only_push_listed).toBe(false));
    stop();
    api.git["web"]!.push = true;
    source.emit({ type: "identities_changed" });
    await settle();
    expect(store.git?.only_push_listed).toBe(false);
  });

  it("starts without a live source", async () => {
    const store = new WorkspaceGitStore(stubApi(api), undefined);
    store.start("web")();
    await vi.waitFor(() => expect(store.status).toBe("ready"));
  });
});

describe("identities of a workspace", () => {
  it("adds one, last, and refuses a collision with the host's words", async () => {
    const store = make();
    await store.load("web");
    expect((await store.attach(2)).ok).toBe(true);
    expect(store.git?.identities.map((i) => i.label)).toEqual([
      "Work",
      "Personal",
    ]);
    expect(await store.attach(3)).toEqual({
      ok: false,
      message: "Work and Other both cover github.com/acme; narrow one.",
    });
    expect(store.git?.identities).toHaveLength(2);
  });

  it("puts them in a new order and takes one off", async () => {
    const store = make();
    await store.load("web");
    await store.attach(2);
    expect((await store.setIdentities([2, 1])).ok).toBe(true);
    expect(store.git?.identities.map((i) => i.id)).toEqual([2, 1]);
    expect((await store.detach(2)).ok).toBe(true);
    expect(store.git?.identities.map((i) => i.id)).toEqual([1]);
    expect(await store.detach(2)).toEqual({
      ok: false,
      message: "Refused.",
    });
    expect((await store.setIdentities([1, 3])).ok).toBe(false);
  });

  it("says when the service is down", async () => {
    const store = make();
    await store.load("web");
    api.down = true;
    const down = { ok: false, message: "Puddle's service isn't answering." };
    expect(await store.attach(2)).toEqual(down);
    expect(await store.detach(1)).toEqual(down);
    expect(await store.setIdentities([1])).toEqual(down);
    expect(await store.setSwitches({ only_push_listed: false })).toEqual(down);
    expect(await store.setToggles(repoRow(7), true, true)).toEqual(down);
    expect(await store.removeRepo(repoRow(7))).toEqual(down);
    expect(
      await store.addRepo({
        host: "github.com",
        owner: "a",
        repo: "b",
        pull: true,
        push: true,
      }),
    ).toEqual(down);
    expect(
      await store.cloneRepo({
        url: "https://github.com/a/b",
        pull: true,
        push: true,
      }),
    ).toEqual(down);
  });
});

describe("switches and the table", () => {
  it("sets either switch", async () => {
    const store = make();
    await store.load("web");
    await store.setSwitches({ only_pull_listed: true });
    expect(store.git).toMatchObject({
      only_pull_listed: true,
      only_push_listed: true,
    });
    await store.setSwitches({ only_push_listed: false });
    expect(store.git).toMatchObject({
      only_pull_listed: true,
      only_push_listed: false,
    });
  });

  it("lists a repository, and refuses one that is already there", async () => {
    const store = make();
    await store.load("web");
    const row = {
      host: "github.com",
      owner: "acme",
      repo: "billing",
      pull: true,
      push: false,
    };
    expect((await store.addRepo(row)).ok).toBe(true);
    expect(store.git?.repos.map((r) => r.repo)).toEqual(["repo-7", "billing"]);
    expect(await store.addRepo(row)).toEqual({
      ok: false,
      message: "That repository is already listed.",
    });
  });

  it("clones a repository into the workspace, then reads the workspace and the table again", async () => {
    const store = make();
    await store.load("web");
    const repo = {
      url: "https://github.com/acme/billing",
      pull: true,
      push: true,
    };
    expect((await store.cloneRepo(repo)).ok).toBe(true);
    expect(api.bodies.at(-1)).toEqual({ kind: "clone", ...repo });
    expect(refresh).toHaveBeenCalledOnce();
    expect(store.git?.repos.map((r) => r.repo)).toEqual(["repo-7", "billing"]);
    expect(await store.cloneRepo(repo)).toEqual({
      ok: false,
      message: "That repository is already on the list.",
    });
  });

  it("changes a row's toggles and removes a row; a row already gone counts as removed", async () => {
    const store = make();
    await store.load("web");
    const row = store.git!.repos[0]!;
    expect((await store.setToggles(row, false, true)).ok).toBe(true);
    expect(store.git?.repos[0]).toMatchObject({ pull: false, push: true });
    expect(await store.setToggles(repoRow(404), true, true)).toEqual({
      ok: false,
      message: "Refused.",
    });
    expect((await store.removeRepo(row)).ok).toBe(true);
    expect(store.git?.repos).toEqual([]);
    expect((await store.removeRepo(row)).ok).toBe(true);
    api.refuse = { status: 500, message: "x" };
    expect(await store.removeRepo(repoRow(1))).toEqual({
      ok: false,
      message: "Puddle couldn't remove the repository.",
    });
  });
});

describe("a live update or a save", () => {
  it.each([
    [
      "an event",
      (_store: WorkspaceGitStore) =>
        source.emit({ type: "workspace_git_changed", workspace: "web" }),
    ],
    ["a resync", (_store: WorkspaceGitStore) => source.resync()],
    [
      "listing a repository",
      (store: WorkspaceGitStore) =>
        store.addRepo({
          host: "github.com",
          owner: "acme",
          repo: "billing",
          pull: true,
          push: false,
        }),
    ],
    [
      "a clone",
      (store: WorkspaceGitStore) =>
        store.cloneRepo({
          url: "https://github.com/acme/web",
          pull: true,
          push: true,
        }),
    ],
  ])("reads again without flashing the page on %s", async (_name, trigger) => {
    const store = make();
    const stop = store.start("web");
    await vi.waitFor(() => expect(store.status).toBe("ready"));
    await expectQuietReload({
      api,
      status: () => store.status,
      shown: () => store.git,
      trigger: () => trigger(store),
    });
    stop();
  });
});
