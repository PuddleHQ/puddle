// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import { draftFromWorkspace } from "./draft.ts";
import { copyName } from "./model.ts";

describe("draftFromWorkspace", () => {
  const record = workspace("api", {
    repositories: [
      {
        entry: "e1",
        url: "https://github.com/acme/api.git",
        directory: "api",
        branch: "main",
      },
      {
        entry: "e2",
        url: "https://github.com/acme/docs.git",
        directory: "handbook",
        branch: null,
      },
    ],
    image: "ghcr.io/acme/dev:1",
    memory_mib: 6144,
    start_folder: "api/src",
    accent: "orange",
  });

  it("carries each field of the record", () => {
    const draft = draftFromWorkspace(record, [record], 3);
    expect(draft.name).toBe("api 2");
    expect(draft.nameTouched).toBe(true);
    expect(draft.image).toBe("ghcr.io/acme/dev:1");
    expect(draft.memoryGib).toBe("6");
    expect(draft.cpusChosen).toBe(3);
    expect(draft.startFolder).toBe("api/src");
    expect(draft.accent).toBe("orange");
    expect(
      draft.rows.map((r) => [r.key, r.url, r.directory, r.source]),
    ).toEqual([
      [1, "https://github.com/acme/api.git", "", "address"],
      [2, "https://github.com/acme/docs.git", "handbook", "address"],
    ]);
  });

  it("follows the defaults where the record has no value of its own", () => {
    const draft = draftFromWorkspace(workspace("bare"), [], null);
    expect(draft.cpusChosen).toBeNull();
    expect(draft.startFolder).toBe("");
    expect(draft.accent).toBeNull();
    expect(draft.name).toBe("bare 2");
  });

  it("carries no secret: no password in an address, no identity, no push block", () => {
    const secret = workspace("api", {
      repositories: [
        {
          entry: "e1",
          url: "https://ci-bot:ghp_SECRET123@github.com/acme/api.git",
          directory: "api",
          branch: null,
        },
      ],
      identities: [{ basis: "chosen", identity: "work-login", warning: null }],
    });
    const draft = draftFromWorkspace(secret, [secret], null);
    expect(draft.rows).toEqual([
      {
        key: 1,
        source: "address",
        localPath: "",
        url: "https://github.com/acme/api.git",
        directory: "",
        identity: null,
        listedBy: null,
        pushBlock: null,
        push: true,
      },
    ]);
    expect(JSON.stringify(draft)).not.toMatch(/SECRET|ci-bot|work-login/);
  });

  it("has no rows for a workspace with an empty disk", () => {
    const scratch = workspace("scratch-1", { repositories: [] });
    expect(draftFromWorkspace(scratch, [scratch], null).rows).toEqual([]);
  });
});

describe("copyName", () => {
  const named = (...names: string[]) => names.map((name) => ({ name }));

  it("adds 2, then the next number no workspace has taken, ignoring case", () => {
    expect(copyName("api", named("api"))).toBe("api 2");
    expect(copyName("api", named("api", "API 2"))).toBe("api 3");
    expect(copyName("api", named("api", "api 2", "api 4"))).toBe("api 3");
  });

  it("copies a copy by its base name", () => {
    expect(copyName("api 2", named("api", "api 2"))).toBe("api 3");
  });

  it("cuts a long name so the copy still fits 60 characters", () => {
    const long = "x".repeat(60);
    const copy = copyName(long, named(long));
    expect(copy).toBe("x".repeat(58) + " 2");
    expect(copy).toHaveLength(60);
  });
});
