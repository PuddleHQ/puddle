// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it, vi } from "vitest";
const post = vi.hoisted(() => vi.fn());
vi.mock("#lib/api/client.ts", () => ({ api: { POST: post } }));

import { decidedBy, runCheck, verdictLine, type RuleCheck } from "./check.ts";

const own = {
  rule_id: 7,
  pattern: "example.com",
  pattern_kind: "exact",
  set: null,
} as const;

function check(patch: Partial<RuleCheck>): RuleCheck {
  return {
    host: "example.com",
    port: null,
    verdict: "asks",
    decided_by: null,
    blocked_by: null,
    ...patch,
  };
}

describe("runCheck", () => {
  it("posts the trimmed address and the workspace and returns the answer", async () => {
    const answer = check({ verdict: "allowed", decided_by: own });
    post.mockResolvedValueOnce({ data: answer });
    expect(await runCheck("  example.com  ", "g07jxx5q")).toEqual({
      ok: true,
      check: answer,
    });
    expect(post).toHaveBeenLastCalledWith("/api/rules/check", {
      body: { target: "example.com", workspace: "g07jxx5q" },
    });
  });

  it("gives the service's own words when it refuses the address", async () => {
    post.mockResolvedValueOnce({
      error: { message: "enter a URL or a host" },
      response: { status: 422 },
    });
    expect(await runCheck("%%", "w")).toEqual({
      ok: false,
      message: "Enter a URL or a host.",
    });
  });

  it("says the service is not answering when the call throws", async () => {
    post.mockRejectedValueOnce(new Error("offline"));
    expect(await runCheck("a.com", "w")).toEqual({
      ok: false,
      message: "Puddle's service isn't answering.",
    });
  });
});

describe("decidedBy", () => {
  it("is empty when nothing decided", () => {
    expect(decidedBy(check({}))).toBe("");
  });
  it("names your own rule by its pattern", () => {
    expect(decidedBy(check({ decided_by: own }))).toBe("your rule example.com");
  });
  it("names a rule in a set you made", () => {
    expect(
      decidedBy(
        check({
          decided_by: {
            rule_id: 3,
            pattern: "*.tracker.example",
            pattern_kind: "suffix",
            set: "Blocked sites",
          },
        }),
      ),
    ).toBe("the rule *.tracker.example in the rule set Blocked sites");
  });
  it("names a built-in set alone", () => {
    expect(
      decidedBy(
        check({
          decided_by: {
            rule_id: null,
            pattern: null,
            pattern_kind: "exact",
            set: "GitHub",
          },
        }),
      ),
    ).toBe("the rule set GitHub");
  });
});

describe("verdictLine", () => {
  it("says allowed with the rule and the port", () => {
    expect(
      verdictLine(check({ verdict: "allowed", port: 8443, decided_by: own })),
    ).toBe(
      "Allowed: example.com:8443 is let through by your rule example.com.",
    );
  });
  it("says denied", () => {
    expect(verdictLine(check({ verdict: "denied", decided_by: own }))).toBe(
      "Denied: example.com is refused by your rule example.com.",
    );
  });
  it("says blocked with the reason when the proxy refuses before the rules", () => {
    const blocked_by = {
      reason: "toggle:loopback",
      message: "localhost is a loopback address, and that toggle is off",
    };
    expect(verdictLine(check({ host: "localhost", blocked_by }))).toBe(
      "Blocked: localhost is a loopback address, and that toggle is off.",
    );
    expect(
      verdictLine(
        check({
          host: "localhost",
          verdict: "allowed",
          decided_by: own,
          blocked_by,
        }),
      ),
    ).toBe(
      "Blocked: localhost is a loopback address, and that toggle is off. The rules alone would say: Allowed: localhost is let through by your rule example.com.",
    );
  });
  it("says a request would wait in the Inbox when no rule covers it", () => {
    expect(verdictLine(check({ port: 443 }))).toBe(
      "Asks: no rule covers example.com, so a request to example.com:443 would wait in the Inbox.",
    );
  });
});
