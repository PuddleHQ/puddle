// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { connection } from "#lib/testing/fake-audit.ts";
import { refusedActivityHref, refusedDestinations } from "./refused.ts";

const blocked = (
  id: number,
  host: string,
  port: number,
  reason: string,
  ts: number,
) => connection(id, { host, port, decision: "blocked", reason, ts });

describe("the destinations refused by design", () => {
  it("is empty when no record is a UDP or IPv6 refusal", () => {
    expect(
      refusedDestinations([
        connection(1),
        blocked(2, "repo.example.org", 22, "ssh_unsupported", 5),
        connection(3, { reason: "udp_unsupported", decision: "allow" }),
      ]),
    ).toEqual([]);
  });

  it("names a UDP destination with its count and newest time", () => {
    expect(
      refusedDestinations([
        blocked(1, "192.0.2.9", 9999, "udp_unsupported", 1000),
        blocked(2, "192.0.2.9", 9999, "udp_unsupported", 3000),
      ]),
    ).toEqual([
      {
        reason: "udp_unsupported",
        destination: "192.0.2.9:9999",
        count: 2,
        lastSeen: 3000,
      },
    ]);
  });

  it("brackets an IPv6 address and lists the newest destination first", () => {
    expect(
      refusedDestinations([
        blocked(1, "192.0.2.9", 9999, "udp_unsupported", 1000),
        blocked(2, "2001:db8::9", 443, "ipv6_unsupported", 2000),
      ]),
    ).toEqual([
      {
        reason: "ipv6_unsupported",
        destination: "[2001:db8::9]:443",
        count: 1,
        lastSeen: 2000,
      },
      {
        reason: "udp_unsupported",
        destination: "192.0.2.9:9999",
        count: 1,
        lastSeen: 1000,
      },
    ]);
  });

  it("links to Activity on the workspace and reason over the last hour", () => {
    expect(refusedActivityHref("web-shop", "ipv6_unsupported")).toBe(
      "/activity?workspace=web-shop&q=ipv6_unsupported&range=1h",
    );
  });
});
