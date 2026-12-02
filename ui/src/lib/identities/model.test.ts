// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { credential, identity, profile } from "#lib/testing/fake-identities.ts";
import {
  authorDiffers,
  authorFill,
  authorProblem,
  azLoginCommand,
  azNote,
  azSource,
  canSignIn,
  checkFromLast,
  checkOf,
  coverageOf,
  coverageProblem,
  coverageText,
  covering,
  credentialChip,
  credentialKey,
  describeSource,
  foundLabel,
  hasAuthor,
  hasOwner,
  hostProblem,
  identityProblem,
  identityStatus,
  labelProblem,
  moved,
  movedTo,
  needsOrg,
  signedOutCheck,
  tenantProblem,
  orgProblem,
  parseOwners,
  requestOf,
  seenText,
  sourceLabel,
  sourceOf,
  statusWord,
  toggleOwner,
  tokenProblem,
  UNTESTED,
  usedBy,
  type Check,
  type FoundAccount,
  type Source,
} from "./model.ts";

const gh: Source = { kind: "gh", host: "github.com", account: "tijs-work" };
const gcm: Source = {
  kind: "git_credential",
  host: "dev.azure.com",
  path: "contoso",
  username: null,
};
const gcmUser: Source = {
  kind: "git_credential",
  host: "github.com",
  path: "me",
  username: "me",
};
const stored: Source = {
  kind: "stored",
  id: "tok-1",
  host: "dev.azure.com",
  org: "contoso",
};
const storedPlain: Source = { ...stored, host: "github.com", org: null };

describe("codes from a newer host", () => {
  it("answers a read's origin and a found account's route with the raw code", () => {
    const check = {
      state: "ok",
      seen: { at: 1_000_000, by: "future" },
    } as unknown as Check;
    expect(seenText(check, 1_240_000)).toMatch(/by future$/);
    const found = {
      account: "a",
      host: "h",
      org: null,
      via: "future",
    } as unknown as FoundAccount;
    expect(foundLabel(found)).toBe("a on h (future)");
  });
  it("labels a source kind it does not know instead of returning undefined", () => {
    const future = { kind: "future", host: "h" } as unknown as Source;
    expect(describeSource(future)).toBe("future source");
    expect(sourceLabel(future)).toBe("future");
  });
});

describe("describing a source", () => {
  // The host words the same sources the same way (`SourceSpec::describe`, tested in puddle-api's
  // credentials HTTP tests and in puddle-secrets); a notice finds its credential by this text.
  it("matches the host's wording", () => {
    expect(describeSource(gh)).toBe("gh account tijs-work on github.com");
    expect(describeSource(gcm)).toBe(
      "Git credential for https://dev.azure.com/contoso",
    );
    expect(describeSource(gcmUser)).toBe(
      "Git credential for https://github.com/me (account me)",
    );
    expect(describeSource(stored)).toBe("stored token tok-1 for dev.azure.com");
  });

  it("labels a source for a chip", () => {
    expect(sourceLabel(gh)).toBe("gh · tijs-work");
    expect(sourceLabel(gcm)).toBe(
      "Git Credential Manager · dev.azure.com/contoso",
    );
    expect(sourceLabel(stored)).toBe("Pasted token · contoso");
    expect(sourceLabel(storedPlain)).toBe("Pasted token");
  });
});

describe("coverage", () => {
  it("says what a credential covers", () => {
    expect(coverageText({ owners: [], rest_of_host: true }, "github.com")).toBe(
      "the rest of github.com",
    );
    expect(coverageText({ owners: ["a", "b"], rest_of_host: false }, "h")).toBe(
      "a, b",
    );
    expect(coverageText({ owners: ["a"], rest_of_host: true }, "h")).toBe(
      "a and the rest of h",
    );
    expect(coverageText({ owners: [], rest_of_host: false }, "h")).toBe(
      "nothing",
    );
    expect(
      credentialChip(credential({ source: gh, owners: ["acme"], rest: false })),
    ).toBe("gh · tijs-work · github.com: acme");
  });

  it("parses owners as typed", () => {
    expect(parseOwners("Acme, acme-labs  acme")).toEqual({
      ok: true,
      owners: ["acme", "acme-labs"],
    });
    expect(parseOwners("")).toEqual({ ok: true, owners: [] });
    const bad = parseOwners("acme, bad/owner");
    expect(bad.ok).toBe(false);
    expect(!bad.ok && bad.message).toContain("bad/owner");
  });

  it("wants an owner or the rest of the host", () => {
    expect(coverageProblem({ owners: [], rest_of_host: false })).toMatch(
      /Name an owner/,
    );
    expect(coverageProblem({ owners: [], rest_of_host: true })).toBeNull();
    expect(coverageProblem({ owners: ["a"], rest_of_host: false })).toBeNull();
  });

  it("finds the identity that covers an owner, the exact owner first", () => {
    const work = identity(1, {
      credentials: [credential({ owners: ["acme"], rest: false })],
    });
    const personal = identity(2, { credentials: [credential({ rest: true })] });
    const azure = identity(3, {
      credentials: [
        credential({ host: "dev.azure.com", owners: ["contoso"], rest: false }),
      ],
    });
    expect(covering([personal, work], "github.com", "Acme")).toBe(work);
    expect(covering([personal, work], "GitHub.com", "other")).toBe(personal);
    expect(covering([work], "github.com", "other")).toBeNull();
    expect(covering([azure], "dev.azure.com", "contoso")).toBe(azure);
    expect(covering([], "github.com", "x")).toBeNull();
  });
});

describe("what a found account becomes", () => {
  const found = (over: Partial<FoundAccount>): FoundAccount => ({
    via: "gh",
    host: "github.com",
    account: "me",
    org: null,
    signed_in: true,
    ...over,
  });

  it("turns each listing into its source and its first coverage", () => {
    expect(sourceOf(found({}))).toEqual({
      kind: "gh",
      host: "github.com",
      account: "me",
    });
    expect(coverageOf(found({}))).toEqual({ owners: [], rest_of_host: true });
    expect(sourceOf(found({ via: "gcm_github" }))).toEqual(gcmUser);
    expect(coverageOf(found({ via: "gcm_github" }))).toEqual({
      owners: [],
      rest_of_host: true,
    });
    const azure = found({
      via: "gcm_azure_repos",
      host: "dev.azure.com",
      org: "Contoso",
    });
    // The path is the organisation as the helper lists it; what it covers is kept lower-case.
    expect(sourceOf(azure)).toEqual({ ...gcm, path: "Contoso" });
    expect(coverageOf(azure)).toEqual({
      owners: ["contoso"],
      rest_of_host: false,
    });
  });

  it("cannot use an Azure DevOps entry with no organisation", () => {
    const orphan = found({ via: "gcm_azure_repos", host: "dev.azure.com" });
    expect(sourceOf(orphan)).toBeNull();
    expect(coverageOf(orphan)).toEqual({ owners: [], rest_of_host: true });
  });

  it("words an account for a list", () => {
    expect(foundLabel(found({}))).toBe("me on github.com (GitHub CLI)");
    expect(
      foundLabel(
        found({
          via: "gcm_azure_repos",
          host: "dev.azure.com",
          org: "contoso",
        }),
      ),
    ).toBe("me on dev.azure.com/contoso (Git Credential Manager)");
  });
});

describe("checks", () => {
  it("reads a check result and words each state", () => {
    expect(
      checkOf({
        readable: true,
        problem: null,
        needs_sign_in: false,
        fix_step: null,
      }),
    ).toEqual({
      state: "ok",
    });
    expect(
      checkOf({
        readable: false,
        problem: "gone",
        needs_sign_in: true,
        fix_step: null,
      }),
    ).toEqual({
      state: "problem",
      message: "gone",
      needsSignIn: true,
    });
    expect(
      checkOf({
        readable: false,
        problem: null,
        needs_sign_in: false,
        fix_step: null,
      }),
    ).toMatchObject({ message: "Puddle can't read it" });
    const words = (c: Check) => statusWord(c);
    expect(words(UNTESTED)).toBe("Not tested");
    expect(words({ state: "checking" })).toBe("Checking…");
    expect(words({ state: "ok" })).toBe("OK");
    expect(words({ state: "problem", message: "", needsSignIn: true })).toBe(
      "Sign in needed",
    );
    expect(words({ state: "problem", message: "", needsSignIn: false })).toBe(
      "Problem",
    );
  });

  it("keys a check by host and source", () => {
    expect(credentialKey(credential({ source: gh }))).toBe(
      "github.com|gh account tijs-work on github.com",
    );
  });

  it("takes the worst of an identity's checks", () => {
    const ok: Check = { state: "ok" };
    const signIn: Check = { state: "problem", message: "", needsSignIn: true };
    const broken: Check = { state: "problem", message: "", needsSignIn: false };
    expect(identityStatus([])).toEqual(UNTESTED);
    expect(identityStatus([ok, ok])).toEqual(ok);
    expect(identityStatus([ok, UNTESTED])).toEqual(UNTESTED);
    expect(identityStatus([ok, { state: "checking" }, UNTESTED])).toEqual({
      state: "checking",
    });
    expect(identityStatus([ok, signIn, UNTESTED])).toEqual(signIn);
    expect(identityStatus([signIn, broken])).toEqual(broken);
  });
});

describe("what a form checks", () => {
  it("checks a name against the others", () => {
    expect(labelProblem("", [])).toMatch(/Give the identity a name/);
    expect(labelProblem("x".repeat(65), [])).toMatch(/at most 64/);
    expect(labelProblem(" work ", ["Work"])).toMatch(/already called work/);
    expect(labelProblem("Work", ["Personal"])).toBeNull();
  });

  it("checks the author", () => {
    expect(authorProblem("", "a@b")).toMatch(/name/);
    expect(authorProblem("A", "")).toMatch(/email/);
    expect(authorProblem("A", "a b@c")).toMatch(/@/);
    expect(authorProblem("A", "no-at-sign")).toMatch(/@/);
    expect(authorProblem("A", "a@b.example")).toBeNull();
  });

  it("reports the first problem of an identity, with its field", () => {
    const ok = { label: "Work", name: "A", email: "a@b.example" };
    expect(identityProblem(ok, [])).toBeNull();
    expect(identityProblem({ ...ok, label: "" }, [])?.field).toBe("label");
    expect(identityProblem({ ...ok, name: " " }, [])?.field).toBe("name");
    expect(identityProblem({ ...ok, email: "x" }, [])?.field).toBe("email");
    expect(identityProblem({ ...ok, email: "" }, [])?.field).toBe("email");
  });

  it("checks a pasted token's host, organisation and value", () => {
    expect(hostProblem("")).toMatch(/Enter the Git host/);
    expect(hostProblem("nodots")).toMatch(/not a host/);
    expect(hostProblem("bad host.com")).toMatch(/not a host/);
    expect(hostProblem("github.com")).toBeNull();
    expect(orgProblem("")).toMatch(/organisation/);
    expect(orgProblem("contoso")).toBeNull();
    expect(tokenProblem("")).toMatch(/Paste/);
    expect(tokenProblem("a b")).toMatch(/no spaces/);
    expect(tokenProblem(" ghp_x ")).toBeNull();
    expect(needsOrg(" Dev.Azure.com ")).toBe(true);
    expect(needsOrg("github.com")).toBe(false);
  });
});

describe("small helpers", () => {
  it("moves an item one place", () => {
    expect(moved([1, 2, 3], 2, -1)).toEqual([2, 1, 3]);
    expect(moved([1, 2, 3], 2, 1)).toEqual([1, 3, 2]);
    expect(moved([1, 2, 3], 1, -1)).toEqual([1, 2, 3]);
    expect(moved([1, 2, 3], 3, 1)).toEqual([1, 2, 3]);
    expect(moved([1, 2, 3], 9, 1)).toEqual([1, 2, 3]);
  });

  it("moves an item to where another sits", () => {
    expect(movedTo([1, 2, 3], 3, 1)).toEqual([3, 1, 2]);
    expect(movedTo([1, 2, 3], 1, 3)).toEqual([2, 3, 1]);
    expect(movedTo([1, 2, 3], 2, 2)).toEqual([1, 2, 3]);
    expect(movedTo([1, 2, 3], 9, 1)).toEqual([1, 2, 3]);
    expect(movedTo([1, 2, 3], 1, 9)).toEqual([1, 2, 3]);
  });

  it("says how many workspaces use an identity", () => {
    expect(usedBy(identity(1))).toBe("Not used yet");
    expect(usedBy(identity(1, { workspaces: ["a"] }))).toBe(
      "Used by 1 workspace",
    );
    expect(usedBy(identity(1, { workspaces: ["a", "b"] }))).toBe(
      "Used by 2 workspaces",
    );
  });

  it("makes the request that saves an identity as it is", () => {
    const one = identity(1);
    expect(requestOf(one)).toEqual({
      label: one.label,
      author: one.author,
      credentials: one.credentials.map(({ host, source, covers }) => ({
        host,
        source,
        covers,
      })),
    });
    expect(requestOf(one, []).credentials).toEqual([]);
  });
});

describe("the host's record of a read", () => {
  const last = {
    readable: true,
    problem: null,
    needs_sign_in: false,
    fix_step: null,
    checked_at: 1_000_000,
    by: "injection" as const,
  };

  it("is untested before any read, else the outcome with when and by what", () => {
    expect(checkFromLast(null)).toEqual(UNTESTED);
    expect(checkFromLast(last)).toEqual({
      state: "ok",
      seen: { at: 1_000_000, by: "injection" },
    });
    expect(
      checkFromLast({
        ...last,
        readable: false,
        needs_sign_in: true,
        fix_step: null,
        problem: "gone",
        by: "test",
      }),
    ).toEqual({
      state: "problem",
      message: "gone",
      needsSignIn: true,
      seen: { at: 1_000_000, by: "test" },
    });
    expect(
      checkFromLast({ ...last, readable: false, problem: null }),
    ).toMatchObject({ message: "Puddle can't read it" });
  });

  it("says when and by what, in words, and nothing for a check with no record", () => {
    const now = 1_000_000 + 4 * 60_000;
    expect(seenText(checkFromLast(last), now)).toBe(
      "Checked 4 minutes ago by a workspace's request",
    );
    expect(
      seenText(checkFromLast({ ...last, by: "repository_list" }), now),
    ).toBe("Checked 4 minutes ago by a repository list");
    expect(seenText(checkFromLast({ ...last, by: "test" }), now)).toBe(
      "Checked 4 minutes ago by a test",
    );
    expect(seenText({ state: "ok" }, now)).toBe("");
    expect(seenText(UNTESTED, now)).toBe("");
    expect(seenText({ state: "checking" }, now)).toBe("");
  });

  it("leaves the record out of a request that saves the identity", () => {
    const one = identity(1, {
      credentials: [credential({ last_check: last })],
    });
    expect(requestOf(one).credentials[0]).not.toHaveProperty("last_check");
  });
});

describe("what an account offers an identity", () => {
  const mine = profile({ name: "Tijs", email: "1+tijs@users.noreply.example" });

  it("fills only empty author fields unless the user pressed the button", () => {
    const empty = { name: "", email: "" };
    expect(authorFill(empty, mine, false)).toEqual({
      name: "Tijs",
      email: "1+tijs@users.noreply.example",
    });
    expect(authorFill({ name: "  ", email: "" }, mine, false).name).toBe(
      "Tijs",
    );
    const typed = { name: "Tijs V", email: "" };
    expect(authorFill(typed, mine, false)).toEqual({
      name: "Tijs V",
      email: "1+tijs@users.noreply.example",
    });
    expect(authorFill(typed, mine, true).name).toBe("Tijs");
  });

  it("keeps a field the host left out, even when forced", () => {
    const onlyName = profile({ name: "Tijs" });
    expect(
      authorFill({ name: "x", email: "me@example.com" }, onlyName, true),
    ).toEqual({ name: "Tijs", email: "me@example.com" });
    expect(authorFill({ name: "x", email: "y" }, profile(), true)).toEqual({
      name: "x",
      email: "y",
    });
  });

  it("knows whether a profile has an author and whether using it would change anything", () => {
    expect(hasAuthor(profile())).toBe(false);
    expect(hasAuthor(profile({ name: " " }))).toBe(false);
    expect(hasAuthor(profile({ email: "a@b" }))).toBe(true);
    expect(
      authorDiffers(
        { name: "Tijs", email: "1+tijs@users.noreply.example" },
        mine,
      ),
    ).toBe(false);
    expect(authorDiffers({ name: "Other", email: "" }, mine)).toBe(true);
  });

  it("adds and takes out an owner without case or duplicates", () => {
    expect(hasOwner("acme, Labs", "labs")).toBe(true);
    expect(hasOwner("acme", "labs")).toBe(false);
    expect(hasOwner("not valid!, labs", "labs")).toBe(true);
    expect(toggleOwner("", "acme")).toBe("acme");
    expect(toggleOwner("acme", "labs")).toBe("acme, labs");
    expect(toggleOwner("acme, Labs", "labs")).toBe("acme");
    expect(toggleOwner("acme", "ACME")).toBe("");
  });
});

describe("the Azure CLI source", () => {
  const az: Source = {
    kind: "az_cli",
    tenant: "contoso.onmicrosoft.com",
    org: "contoso",
  };
  const azAny: Source = { ...az, org: null };

  it("is worded as the host words it and labelled for a chip", () => {
    expect(describeSource(az)).toBe(
      "Azure CLI account in tenant contoso.onmicrosoft.com for contoso",
    );
    expect(describeSource(azAny)).toBe(
      "Azure CLI account in tenant contoso.onmicrosoft.com",
    );
    expect(sourceLabel(az)).toBe("Azure CLI · contoso.onmicrosoft.com");
  });

  it("builds the source from the form, an empty organisation being none", () => {
    expect(azSource(" contoso.onmicrosoft.com ", " contoso ")).toEqual(az);
    expect(azSource("contoso.onmicrosoft.com", "  ")).toEqual(azAny);
  });

  it("checks a tenant the way the host does", () => {
    expect(tenantProblem("contoso.onmicrosoft.com")).toBeNull();
    expect(tenantProblem("72f988bf-86f1-41af-91ab-2d7cd011db47")).toBeNull();
    for (const bad of ["", "  ", "--help", ".hidden", "a b", "a&b", "x/y"]) {
      expect(tenantProblem(bad), bad).not.toBeNull();
    }
    expect(tenantProblem("a".repeat(257))).not.toBeNull();
  });

  it("tells the user the terminal step and never offers a sign-in", () => {
    expect(azLoginCommand("contoso.onmicrosoft.com")).toBe(
      "az login --tenant contoso.onmicrosoft.com",
    );
    expect(azNote(az)).toContain("`az login --tenant contoso.onmicrosoft.com`");
    expect(azNote(az)).toContain("does not sign in for you");
    expect(canSignIn(az)).toBe(false);
    expect(canSignIn(gh)).toBe(true);
    expect(canSignIn(stored)).toBe(false);
  });

  it("carries the host's step in a check and from a recorded read", () => {
    const result = {
      readable: false,
      problem: "not signed in, or the sign-in has expired",
      needs_sign_in: false,
      fix_step: "Run `az login --tenant t` in a terminal.",
    };
    expect(checkOf(result)).toMatchObject({
      state: "problem",
      needsSignIn: false,
      fixStep: "Run `az login --tenant t` in a terminal.",
    });
    expect(
      checkFromLast({ ...result, checked_at: 1, by: "injection" }),
    ).toMatchObject({ fixStep: "Run `az login --tenant t` in a terminal." });
  });

  it("words a workspace's failed read with the step for the Azure CLI only", () => {
    expect(signedOutCheck(gh)).toMatchObject({ needsSignIn: true });
    const check = signedOutCheck(az);
    expect(check).toMatchObject({ state: "problem", needsSignIn: false });
    expect(check.state === "problem" && check.fixStep).toContain(
      "`az login --tenant contoso.onmicrosoft.com`",
    );
  });

  it("leads a rejected pasted token to Edit and a new token, never to a sign-in", () => {
    const check = signedOutCheck(stored);
    expect(check).toMatchObject({ state: "problem", needsSignIn: false });
    expect(check.state === "problem" && check.fixStep).toContain(
      "Edit this identity and paste a new token",
    );
    expect(statusWord(check)).toBe("Problem");
    expect(canSignIn(stored)).toBe(false);
  });
});
