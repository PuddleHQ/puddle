// SPDX-License-Identifier: AGPL-3.0-or-later
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import {
  cleanCheck,
  dirtyCheck,
  workspace,
} from "#lib/testing/fake-workspaces.ts";
import {
  MAX_NAME_LENGTH,
  MAX_ROOT_DISK_GIB,
  allows,
  cleanRepoUrl,
  diskLabel,
  diskPercent,
  diskWarned,
  rootDiskGrowProblem,
  rootDiskLabel,
  rootDiskReading,
  rootDiskText,
  suggestedRootDiskGib,
  formatMib,
  isDown,
  offersNothing,
  losses,
  nameProblem,
  operationLabel,
  parseMemoryGib,
  repoUrlProblem,
  resolveRepoAddress,
  SSH_HOSTS,
  sshAsHttps,
  sortWorkspaces,
  canRename,
  statusLabel,
  byteCountText,
  elapsedText,
  operationOfStep,
  statusTone,
  stepLabel,
  stepPosition,
  scratchName,
  suggestName,
  type Status,
  type Step,
} from "./model.ts";

const STATUSES: Status[] = [
  "created",
  "starting",
  "running",
  "draining",
  "paused",
  "stopped",
  "crashed",
  "volume_missing",
];

describe("what can be done in each state", () => {
  it("is what the server listed, and nothing it did not", () => {
    const w = workspace("w", {
      status: "running",
      actions: ["stop", "attach"],
    });
    expect(allows(w, "stop")).toBe(true);
    expect(allows(w, "attach")).toBe(true);
    // The status alone would admit more; the screens offer only what the server listed.
    expect(allows(w, "reclaim")).toBe(false);
    expect(allows({ ...w, actions: [] }, "stop")).toBe(false);
  });

  it("offers no button while a workspace is being created or deleted", () => {
    const w = workspace("w", { status: "stopped" });
    expect(offersNothing(w)).toBe(false);
    expect(offersNothing({ ...w, busy: "starting" })).toBe(false);
    expect(offersNothing({ ...w, busy: "creating" })).toBe(true);
    expect(offersNothing({ ...w, busy: "deleting" })).toBe(true);
  });

  it("knows the states with no VM", () => {
    expect(STATUSES.filter(isDown)).toEqual([
      "created",
      "stopped",
      "crashed",
      "volume_missing",
    ]);
  });
});

describe("words", () => {
  it("has a label and a tone for every status", () => {
    for (const status of STATUSES) {
      expect(statusLabel(status)).not.toBe("");
      expect(["ok", "busy", "warn", "bad", "idle"]).toContain(
        statusTone(status),
      );
    }
    expect(statusLabel("created")).toBe("Not started");
    expect(statusTone("running")).toBe("ok");
    expect(statusTone("crashed")).toBe("bad");
  });

  it("has a label for every step and operation", () => {
    const steps: Step[] = [
      "preparing_volume",
      "pulling_image",
      "unpacking_image",
      "cloning",
      "starting",
      "syncing",
      "checking",
      "reclaiming",
      "stopping",
      "removing",
      "done",
      "failed",
    ];
    for (const step of steps) expect(stepLabel(step)).not.toBe("");
    expect(stepLabel("preparing_editor")).toBe("Preparing the editor");
    expect(operationLabel("deleting")).toBe("Deleting");
  });

  it("tells the operation from a step alone", () => {
    expect(operationOfStep("cloning")).toBe("creating");
    expect(operationOfStep("unpacking_image")).toBe("creating");
    expect(operationOfStep("preparing_editor")).toBe("starting");
    expect(operationOfStep("syncing")).toBe("starting");
    expect(operationOfStep("stopping")).toBe("stopping");
    expect(operationOfStep("removing")).toBe("deleting");
    expect(operationOfStep("reclaiming")).toBe("reclaiming");
    expect(operationOfStep("done")).toBeNull();
    expect(operationOfStep("failed")).toBeNull();
  });

  it("places a step in its operation", () => {
    expect(stepPosition("creating", "cloning")).toEqual({ index: 3, of: 3 });
    expect(stepPosition("starting", "starting")).toEqual({ index: 1, of: 3 });
    expect(stepPosition("starting", "waiting_for_agent")).toEqual({
      index: 2,
      of: 3,
    });
    expect(stepPosition("deleting", "removing")).toEqual({ index: 2, of: 2 });
    expect(stepPosition("reclaiming", "reclaiming")).toEqual({
      index: 1,
      of: 1,
    });
    expect(stepPosition("creating", "stopping")).toBeNull();
  });
});

describe("image download counts", () => {
  it("prints bytes done of the total with a whole percent, and just the bytes without a total", () => {
    const mib = 1024 * 1024;
    expect(byteCountText({ done: 120 * mib, total: 480 * mib })).toBe(
      "120 MB of 480 MB, 25 %",
    );
    expect(byteCountText({ done: 0, total: 480 * mib })).toBe(
      "0 B of 480 MB, 0 %",
    );
    expect(byteCountText({ done: 3 * mib, total: null })).toBe("3.0 MB");
    expect(byteCountText(null)).toBeNull();
  });

  it("never reads past 100 % when the count overshoots", () => {
    expect(byteCountText({ done: 2048, total: 1024 })).toBe(
      "2.0 KB of 1.0 KB, 100 %",
    );
  });
});

describe("elapsed time", () => {
  it("prints seconds under a minute, then minutes with zero-padded seconds", () => {
    expect(elapsedText(0)).toBe("0 s");
    expect(elapsedText(8.9)).toBe("8 s");
    expect(elapsedText(65)).toBe("1 min 05 s");
    expect(elapsedText(125)).toBe("2 min 05 s");
  });
});

describe("suggested names", () => {
  it("suggests the repository's own name as typed, without a slug", () => {
    expect(suggestName("https://github.com/acme/Ledger_Service.git")).toBe(
      "Ledger_Service",
    );
    expect(suggestName("https://github.com/acme/web-shop/")).toBe("web-shop");
    expect(suggestName("https://example.org/a/b.git?x=1#y")).toBe("b");
    expect(suggestName("")).toBe("");
    expect(
      suggestName("https://dev.azure.com/qaorg/qa%20proj/_git/qa%20repo"),
    ).toBe("qa repo");
    expect(suggestName("https://h/o/100%.git")).toBe("100%");
    expect(suggestName("https://github.com/acme/tauri.git")).toBe("tauri");
    expect(suggestName("/home/me/Shop API \u00fc")).toBe("Shop API \u00fc");
    expect(suggestName(`https://h/${"x".repeat(80)}`)).toHaveLength(
      MAX_NAME_LENGTH,
    );
    expect(
      nameProblem(
        suggestName("https://github.com/acme/Ledger_Service.git"),
        null,
        [],
      ),
    ).toBeNull();
  });

  it("allows the longest name and refuses one more", () => {
    expect(nameProblem("a".repeat(MAX_NAME_LENGTH), null, [])).toBeNull();
    expect(nameProblem("a".repeat(MAX_NAME_LENGTH + 1), null, [])).toMatch(
      /at most 60/,
    );
  });

  it("takes the old reserved and label-only names as plain text", () => {
    for (const ok of ["tauri", "m--x", "Web", "a b", "a_b", "-a", "a-"])
      expect(nameProblem(ok, null, []), ok).toBeNull();
  });
});

describe("scratch names", () => {
  it("is scratch-1 with nothing taken", () => {
    expect(scratchName([])).toBe("scratch-1");
  });

  it("takes the smallest free number, skipping a taken one in any case", () => {
    const all = [{ name: "scratch-1" }, { name: "Scratch-2" }, { name: "x" }];
    expect(scratchName(all)).toBe("scratch-3");
    expect(scratchName([{ name: "scratch-2" }])).toBe("scratch-1");
  });
});

describe("repository URLs", () => {
  const otherHost =
    "Puddle reads SSH addresses of GitHub, GitLab, Bitbucket and Azure DevOps. For another host, use the repository's HTTPS URL.";
  it.each([
    ["https://github.com/acme/web-shop.git", null],
    ["  https://github.com/acme/web-shop.git  ", null],
    ["HTTPS://GitHub.com/acme/x", null],
    ["https://host:8443/x.git", null],
    ["", "Enter the repository's HTTPS URL."],
    ["git@github.com:acme/web-shop.git", null],
    ["ssh://git@github.com/acme/x.git", null],
    ["github.com:acme/x.git", null],
    ["git@git.example.com:acme/x.git", otherHost],
    ["ssh://git@git.example.com/acme/x.git", otherHost],
    ["http://github.com/x.git", "Use an https:// URL."],
    ["ftp://x/y", "Use an https:// URL."],
    ["github.com/acme/x", "Use an https:// URL."],
    ["https://github.com/a b", "The URL must not contain spaces."],
    [
      "https://user:pw@github.com/x.git",
      "Remove the user name and password from the URL; Puddle supplies credentials itself.",
    ],
    [
      "https://token@example.com/x.git",
      "Remove the user name and password from the URL; Puddle supplies credentials itself.",
    ],
    [
      "https://org:pat@dev.azure.com/org/p/_git/r",
      "Remove the user name and password from the URL; Puddle supplies credentials itself.",
    ],
    [
      "https://org:@dev.azure.com/org/p/_git/r",
      "Remove the user name and password from the URL; Puddle supplies credentials itself.",
    ],
    [
      "https://org@dev.azure.com@evil.test/x",
      "Remove the user name and password from the URL; Puddle supplies credentials itself.",
    ],
    ["https://org@dev.azure.com/org/p/_git/r", null],
    ["https://org@org.visualstudio.com/p/_git/r", null],
    ["https://me@github.com:443/a/b.git", null],
    ["https://", "The URL has no host."],
    ["https:///x", "The URL has no host."],
    ["https://:8443/x", "The URL has no host."],
  ])("%j -> %j", (url, problem) => {
    expect(repoUrlProblem(url)).toBe(problem);
  });

  it.each([
    [
      "https://org@dev.azure.com/org/p/_git/r",
      "https://dev.azure.com/org/p/_git/r",
    ],
    [
      "  HTTPS://Org@Dev.Azure.com/org/p/_git/r  ",
      "https://Dev.Azure.com/org/p/_git/r",
    ],
    [
      "https://org@org.visualstudio.com/p/_git/r",
      "https://org.visualstudio.com/p/_git/r",
    ],
    ["https://me@github.com/a/b@c", "https://github.com/a/b@c"],
    // Left as typed, for repoUrlProblem to refuse.
    ["https://token@example.com/x", "https://token@example.com/x"],
    ["https://o:p@dev.azure.com/x", "https://o:p@dev.azure.com/x"],
    ["https://@dev.azure.com/x", "https://@dev.azure.com/x"],
    ["https://org@notgithub.com/x", "https://org@notgithub.com/x"],
    ["git@github.com:a/b.git", "git@github.com:a/b.git"],
    ["https://github.com/a/b", "https://github.com/a/b"],
  ])("cleans %j to %j", (raw, clean) => {
    expect(cleanRepoUrl(raw)).toBe(clean);
  });

  describe("SSH addresses", () => {
    // The same file drives the host's reader (`ssh_address_as_https`).
    const cases = (
      JSON.parse(
        readFileSync(
          // Vitest runs in `ui/`.
          resolve(
            process.cwd(),
            "../crates/puddle-store/tests/data/repo-urls.json",
          ),
          "utf8",
        ),
      ) as {
        ssh_cases: {
          url: string;
          https: string | null;
          refusal?: "host" | "shape" | "shape_repo";
        }[];
      }
    ).ssh_cases;

    it.each(cases)(
      "reads $url like the host does",
      ({ url, https, refusal }) => {
        const converted = sshAsHttps(url);
        if (https !== null) {
          expect(converted).toEqual({ url: https });
          expect(repoUrlProblem(url)).toBeNull();
        } else if (refusal === "host") {
          expect(converted).toEqual({ message: otherHost });
          expect(repoUrlProblem(url)).toBe(otherHost);
        } else if (refusal === "shape") {
          expect(converted).toHaveProperty("message");
          expect(repoUrlProblem(url)).toMatch(
            /not an SSH address Puddle can read/,
          );
        } else {
          // Reads as an address of a Git host that names no repository.
          expect(converted).toHaveProperty("url");
        }
      },
    );

    it("knows the Git hosts the proxy ends SSH for, and no others", () => {
      // The same list drives the proxy's table and the host's reader.
      const listed = (
        JSON.parse(
          readFileSync(
            resolve(
              process.cwd(),
              "../crates/puddle-store/tests/data/repo-urls.json",
            ),
            "utf8",
          ),
        ) as { ssh_hosts: { ssh: string; https: string }[] }
      ).ssh_hosts;
      expect(SSH_HOSTS).toEqual(
        Object.fromEntries(listed.map(({ ssh, https }) => [ssh, https])),
      );
    });

    it("names what to use when the address cannot be read", () => {
      expect(repoUrlProblem("git@github.com:")).toBe(
        "That is not an SSH address Puddle can read. Use git@github.com:owner/repo.git or the repository's HTTPS URL.",
      );
    });
  });

  it("does not take a Windows drive letter for an SSH host", () => {
    expect(repoUrlProblem("C:/repos/x")).toBe("Use an https:// URL.");
  });
});

describe("the repository field", () => {
  const credentials =
    "Remove the user name and password from the URL; Puddle supplies credentials itself.";
  const shorthand =
    "Give owner/repo for a GitHub repository, or the repository's full address.";
  const dots = "The address can't have . or .. as a name in its path.";
  const trailingDot = "Leave out the dot at the end of the host name.";

  it.each([
    // A full https:// address is kept; a bare user name of a known host is dropped.
    ["https://github.com/sharkdp/fd", "https://github.com/sharkdp/fd"],
    ["  https://gitlab.com/a/b.git  ", "https://gitlab.com/a/b.git"],
    [
      "https://git.example.com:8443/acme/x.git",
      "https://git.example.com:8443/acme/x.git",
    ],
    [
      "https://org@dev.azure.com/org/p/_git/r",
      "https://dev.azure.com/org/p/_git/r",
    ],
    // No scheme: https is meant.
    ["github.com/sharkdp/fd", "https://github.com/sharkdp/fd"],
    [
      "gitlab.com/group/sub/project.git",
      "https://gitlab.com/group/sub/project.git",
    ],
    ["git.example.com/acme/x", "https://git.example.com/acme/x"],
    ["dev.azure.com/org/p/_git/r", "https://dev.azure.com/org/p/_git/r"],
    // owner/repo alone: a GitHub repository.
    ["sharkdp/fd", "https://github.com/sharkdp/fd"],
    [" sharkdp/fd.git ", "https://github.com/sharkdp/fd.git"],
    ["sharkdp/fd/", "https://github.com/sharkdp/fd"],
    ["my-org/repo.name", "https://github.com/my-org/repo.name"],
    // An SSH address of a Git host is cloned over HTTPS.
    [
      "git@github.com:sharkdp/hyperfine.git",
      "https://github.com/sharkdp/hyperfine.git",
    ],
    ["ssh://git@gitlab.com/a/b.git", "https://gitlab.com/a/b.git"],
  ])("resolves %j to %j", (typed, url) => {
    expect(resolveRepoAddress(typed)).toEqual({ url });
  });

  it.each([
    [
      "",
      "Enter the repository's address, such as owner/repo or https://github.com/owner/repo.",
    ],
    [
      "   ",
      "Enter the repository's address, such as owner/repo or https://github.com/owner/repo.",
    ],
    // Credentials are refused however the address is written.
    ["https://user:pw@github.com/x/y", credentials],
    ["user:pw@github.com/x/y", credentials],
    ["token@example.com/x/y", credentials],
    ["https://token@example.com/x/y", credentials],
    // Another scheme than https.
    ["http://github.com/x/y", "Use an https:// URL."],
    ["ftp://x/y", "Use an https:// URL."],
    // Not owner/repo and no host.
    ["fd", shorthand],
    ["sharkdp/fd/extra", shorthand],
    ["/sharkdp/fd", shorthand],
    ["C:/repos/x", shorthand],
    // Dot names and a trailing dot on the host name the same repository in another spelling.
    ["./fd", dots],
    ["../fd", dots],
    ["sharkdp/..", dots],
    ["github.com/./fd", dots],
    ["https://github.com/../web", dots],
    ["https://github.com/acme/./web", dots],
    ["github.com./acme/web", trailingDot],
    ["https://github.com./acme/web", trailingDot],
    // SSH: only the four Git hosts.
    [
      "git@git.example.com:acme/x.git",
      "Puddle reads SSH addresses of GitHub, GitLab, Bitbucket and Azure DevOps. For another host, use the repository's HTTPS URL.",
    ],
    ["sharkdp/f d", "The URL must not contain spaces."],
  ])("refuses %j with %j", (typed, message) => {
    expect(resolveRepoAddress(typed)).toEqual({ message });
  });

  it("gives an address the strict check takes for everything it resolves", () => {
    for (const typed of [
      "sharkdp/fd",
      "github.com/sharkdp/fd",
      "git@github.com:a/b.git",
    ]) {
      const resolved = resolveRepoAddress(typed);
      if (!("url" in resolved)) throw new Error(`${typed} did not resolve`);
      expect(repoUrlProblem(resolved.url)).toBeNull();
    }
  });
});

describe("memory", () => {
  it("reads GiB, rounding to MiB; empty means the default", () => {
    expect(parseMemoryGib("")).toEqual({ ok: true, mib: null });
    expect(parseMemoryGib("  ")).toEqual({ ok: true, mib: null });
    expect(parseMemoryGib("8")).toEqual({ ok: true, mib: 8192 });
    expect(parseMemoryGib("0.5")).toEqual({ ok: true, mib: 512 });
    expect(parseMemoryGib("1.5")).toEqual({ ok: true, mib: 1536 });
  });

  it("refuses text and sizes the API would refuse", () => {
    expect(parseMemoryGib("lots")).toEqual({
      ok: false,
      message: "Enter a number of GiB.",
    });
    expect(parseMemoryGib("0.1")).toEqual({
      ok: false,
      message: "Use between 0.25 GiB and 1024 GiB.",
    });
    expect(parseMemoryGib("2000").ok).toBe(false);
  });

  it("formats sizes", () => {
    expect(formatMib(512)).toBe("512 MiB");
    expect(formatMib(8192)).toBe("8 GiB");
    expect(formatMib(1536)).toBe("1.5 GiB");
  });

  it("says what the disk holds, or only its size when unknown", () => {
    expect(diskLabel(workspace("w", { disk_used_mib: 6144 }))).toBe(
      "6 GiB of 32 GiB used",
    );
    expect(diskLabel(workspace("w", { disk_used_mib: null }))).toBe(
      "32 GiB disk",
    );
  });

  it("words a root disk figure from a live reading the way the record's is worded, never above the size", () => {
    expect(rootDiskText(241, 16_384)).toBe("241 MiB of 16 GiB used");
    expect(rootDiskText(16_384, 16_384)).toBe("16 GiB of 16 GiB used");
    expect(rootDiskText(16_385, 16_384)).toBe("16 GiB of 16 GiB used");
    expect(rootDiskText(null, 16_384)).toBe("16 GiB root disk");
    expect(rootDiskText(241, null)).toBeNull();
  });

  it("says what the root disk holds, only its size when unknown, nothing without a sandbox", () => {
    expect(
      rootDiskLabel(
        workspace("w", { root_disk_size_mib: 4096, root_disk_used_mib: 3900 }),
      ),
    ).toBe("3.8 GiB of 4 GiB used");
    expect(
      rootDiskLabel(
        workspace("w", { root_disk_size_mib: 4096, root_disk_used_mib: null }),
      ),
    ).toBe("4 GiB root disk");
    expect(
      rootDiskLabel(
        workspace("w", { root_disk_size_mib: null, root_disk_used_mib: null }),
      ),
    ).toBeNull();
  });

  it("says a stopped workspace's root disk figure is the last reading and when it was read", () => {
    const now = Date.UTC(2026, 11, 11, 12, 0, 0);
    const stopped = (over: Record<string, unknown>) =>
      workspace("w", {
        status: "stopped",
        root_disk_size_mib: 4096,
        root_disk_used_mib: 241,
        root_disk_read_at: now - 3 * 3_600_000,
        ...over,
      });
    expect(rootDiskReading(stopped({}), now)).toBe(
      ", last reading 3 hours ago",
    );
    expect(rootDiskReading(stopped({ root_disk_read_at: null }), now)).toBe("");
    expect(rootDiskReading(stopped({ root_disk_used_mib: null }), now)).toBe(
      "",
    );
    expect(rootDiskReading(stopped({ status: "running" }), now)).toBe("");
  });

  it("rounds the percent down, caps it at full and needs both figures", () => {
    const w = (over: Record<string, unknown>) => workspace("w", over);
    expect(
      diskPercent(
        w({ root_disk_size_mib: 1000, root_disk_used_mib: 949 }),
        "root",
      ),
    ).toBe(94);
    expect(
      diskPercent(
        w({ root_disk_size_mib: 1000, root_disk_used_mib: 5000 }),
        "root",
      ),
    ).toBe(100);
    expect(
      diskPercent(w({ disk_size_mib: 1000, disk_used_mib: 999 }), "volume"),
    ).toBe(99);
    expect(diskPercent(w({ root_disk_size_mib: null }), "root")).toBeNull();
    expect(diskPercent(w({ disk_used_mib: null }), "volume")).toBeNull();
    expect(
      diskPercent(w({ root_disk_size_mib: 0, root_disk_used_mib: 0 }), "root"),
    ).toBeNull();
  });

  it("flags the disks the host listed", () => {
    const w = workspace("w", { disk_warnings: ["volume"] });
    expect(diskWarned(w, "volume")).toBe(true);
    expect(diskWarned(w, "root")).toBe(false);
  });
});

describe("growing the root disk", () => {
  it("suggests ten GiB more, never past what the API takes", () => {
    expect(
      suggestedRootDiskGib(workspace("w", { root_disk_size_mib: 10_240 })),
    ).toBe(20);
    expect(
      suggestedRootDiskGib(workspace("w", { root_disk_size_mib: 10_752 })),
    ).toBe(20);
    expect(
      suggestedRootDiskGib(
        workspace("w", { root_disk_size_mib: MAX_ROOT_DISK_GIB * 1024 }),
      ),
    ).toBe(MAX_ROOT_DISK_GIB);
    expect(
      suggestedRootDiskGib(workspace("w", { root_disk_size_mib: null })),
    ).toBe(10);
  });

  it("names what is wrong with a size and accepts a bigger whole number", () => {
    const w = workspace("w", { root_disk_size_mib: 10_240 });
    expect(rootDiskGrowProblem("", w)).toBe("Enter a whole number of GiB.");
    expect(rootDiskGrowProblem("2.5", w)).toBe("Enter a whole number of GiB.");
    expect(rootDiskGrowProblem("-3", w)).toBe("Enter a whole number of GiB.");
    expect(rootDiskGrowProblem("10", w)).toBe(
      "A root disk only grows: choose more than 10 GiB.",
    );
    expect(rootDiskGrowProblem("3", w)).toContain("choose more than 10 GiB");
    expect(rootDiskGrowProblem("2048", w)).toBe("Choose at most 2047 GiB.");
    expect(rootDiskGrowProblem(" 11 ", w)).toBeNull();
    expect(rootDiskGrowProblem("2047", w)).toBeNull();
  });
});

describe("the list", () => {
  it("sorts by name without touching the input", () => {
    const input = [workspace("b"), workspace("a"), workspace("c")];
    expect(sortWorkspaces(input).map((w) => w.name)).toEqual(["a", "b", "c"]);
    expect(input.map((w) => w.name)).toEqual(["b", "a", "c"]);
  });
});

describe("names", () => {
  const all = [workspace("a", { name: "Web shop" }), workspace("b")];
  const problem = (text: string) => nameProblem(text, all[1]!.id, all);

  it("sorts the list by what the user calls the workspaces", () => {
    expect(sortWorkspaces(all).map((w) => w.name)).toEqual(["b", "Web shop"]);
    expect(
      sortWorkspaces([
        workspace("z", { name: "Same" }),
        workspace("y", { name: "Same" }),
      ]).map((w) => w.id),
    ).toEqual(["w-y", "w-z"]);
  });

  it("accepts a name, trimmed, with spaces, capitals and other scripts", () => {
    for (const ok of ["Web", "  Web 2  ", "Café 日本", "é".repeat(60), "b"])
      expect(problem(ok), ok).toBeNull();
  });

  it("says what is wrong, in words for the person typing", () => {
    expect(problem("")).toBe("Give the workspace a name.");
    expect(problem("   ")).toBe("Give the workspace a name.");
    expect(problem("x".repeat(61))).toBe("Use at most 60 characters.");
    expect(problem("two\nlines")).toBe(
      "Use a single line, without control characters.",
    );
    expect(problem("web SHOP")).toBe(
      'Another workspace is already called "Web shop".',
    );
  });

  it("is not a clash with the workspace's own name", () => {
    expect(nameProblem("web shop", all[0]!.id, all)).toBeNull();
    // A new workspace has no id yet, so every name counts.
    expect(nameProblem("web shop", null, all)).toMatch(/already called/);
  });

  it("allows a rename whenever the workspace is not being created or deleted", () => {
    expect(canRename(workspace("w", { busy: null }))).toBe(true);
    for (const busy of ["starting", "stopping", "reclaiming"] as const)
      expect(canRename(workspace("w", { busy })), busy).toBe(true);
    for (const busy of ["creating", "deleting"] as const)
      expect(canRename(workspace("w", { busy })), busy).toBe(false);
  });
});

describe("what a delete would lose", () => {
  it("is nothing for a clean check", () => {
    expect(losses(cleanCheck("w"))).toEqual([]);
  });

  it("lists each kind per repository, with how many more there are", () => {
    expect(losses(dirtyCheck("w"))).toEqual([
      {
        where: "w",
        what: "Uncommitted changes",
        items: [" M a.md", "?? b.md"],
        more: 3,
      },
      {
        where: "w",
        what: "Commits that are on no remote branch",
        items: ["abc123 Fix it"],
        more: 0,
      },
      {
        where: "",
        what: "Files outside any repository",
        items: ["scratch"],
        more: 0,
      },
    ]);
  });

  it("counts a list that has only a remainder", () => {
    const check = cleanCheck("w", {
      clean: false,
      repos: [
        {
          dir: "r",
          clean: false,
          uncommitted: { items: [], more: 0 },
          unpushed: { items: [], more: 0 },
          stashes: { items: [], more: 2 },
        },
      ],
    });
    expect(losses(check)).toEqual([
      { where: "r", what: "Stashes", items: [], more: 2 },
    ]);
  });
});

describe("create-form address and memory checks", () => {
  it("reads an address with a port that is not a number as an https address, and refuses it", () => {
    expect(resolveRepoAddress("https://github.com:abc/a/b")).toHaveProperty(
      "message",
    );
    expect(repoUrlProblem("https://github.com:99999/a/b")).not.toBeNull();
    expect(repoUrlProblem("https://git.example.com:8443/a/b")).toBeNull();
    expect(resolveRepoAddress("httpgit.example.com:owner/repo.git")).toEqual(
      resolveRepoAddress("git.example.com:owner/repo.git"),
    );
  });

  it("refuses memory spelled in hex or exponent form", () => {
    for (const text of ["0x10", "1e1", "-4", "1."]) {
      expect(parseMemoryGib(text)).toEqual({
        ok: false,
        message: "Enter a number of GiB.",
      });
    }
  });
});
