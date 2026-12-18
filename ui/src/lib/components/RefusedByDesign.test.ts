// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, render, screen, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FakeAudit, connection } from "#lib/testing/fake-audit.ts";
import { FakeSource } from "#lib/testing/fake-inbox.ts";
import { settle } from "#lib/testing/settle.ts";
import { stubApi } from "#lib/testing/stub-api.ts";
import { RefusedStore } from "#lib/stores/refused.svelte.ts";
import RefusedByDesign from "./RefusedByDesign.svelte";

const NOW = 10_000_000;
let api: FakeAudit;

const refusal = (id: number, over: Parameters<typeof connection>[1]) =>
  connection(id, { decision: "blocked", ...over });

async function show() {
  const store = new RefusedStore({
    api: stubApi(api),
    source: new FakeSource(),
    now: () => NOW,
  });
  render(RefusedByDesign, { store, workspace: "demo", now: NOW });
  await settle();
}

beforeEach(() => {
  api = new FakeAudit();
});
afterEach(cleanup);

describe("the refused by design list", () => {
  it("shows nothing when the last hour has no such record", async () => {
    await show();
    expect(
      screen.queryByRole("heading", { name: "Refused by design" }),
    ).toBeNull();
    expect(screen.queryByRole("table")).toBeNull();
  });

  it("lists a UDP destination with its sentence, count and last seen, and links to Activity", async () => {
    api.entries.push(
      refusal(1, {
        host: "192.0.2.9",
        port: 9999,
        reason: "udp_unsupported",
        ts: NOW - 120_000,
      }),
      refusal(2, {
        host: "192.0.2.9",
        port: 9999,
        reason: "udp_unsupported",
        ts: NOW - 60_000,
      }),
    );
    await show();
    const row = within(screen.getByRole("table")).getAllByRole("row")[1]!;
    const cells = within(row).getAllByRole("cell");
    expect(
      cells.map((c) => c.textContent?.replace(/\s+/g, " ").trim()),
    ).toEqual([
      "192.0.2.9:9999",
      "UDP. Puddle carries only TCP and DNS, so a tool that sends UDP (QUIC, WireGuard or NTP, for example) gets no answer.",
      "2",
      "1 minute ago",
    ]);
    expect(
      screen.getByRole("link", { name: "UDP refusals in Activity" }),
    ).toHaveAttribute(
      "href",
      "/activity?workspace=demo&q=udp_unsupported&range=1h",
    );
    expect(screen.queryByRole("link", { name: /IPv6/ })).toBeNull();
  });

  it("lists an IPv6 destination in brackets with its own sentence and link", async () => {
    api.entries.push(
      refusal(1, {
        host: "2001:db8::9",
        port: 443,
        reason: "ipv6_unsupported",
        ts: NOW - 30_000,
      }),
    );
    await show();
    const row = within(screen.getByRole("table")).getAllByRole("row")[1]!;
    const cells = within(row).getAllByRole("cell");
    expect(cells[0]!.textContent).toBe("[2001:db8::9]:443");
    expect(cells[1]!.textContent?.replace(/\s+/g, " ").trim()).toBe(
      "IPv6. Puddle does not carry IPv6, so a tool that connects to an IPv6 address gets a refusal.",
    );
    expect(
      screen.getByRole("link", { name: "IPv6 refusals in Activity" }),
    ).toHaveAttribute(
      "href",
      "/activity?workspace=demo&q=ipv6_unsupported&range=1h",
    );
  });

  it("links to Activity once per reason when both kinds were refused", async () => {
    api.entries.push(
      refusal(1, {
        host: "192.0.2.9",
        port: 9999,
        reason: "udp_unsupported",
        ts: NOW - 60_000,
      }),
      refusal(2, {
        host: "2001:db8::9",
        port: 443,
        reason: "ipv6_unsupported",
        ts: NOW - 30_000,
      }),
    );
    await show();
    expect(
      screen
        .getAllByRole("link")
        .map((a) => [a.textContent?.trim(), a.getAttribute("href")]),
    ).toEqual([
      [
        "UDP refusals in Activity",
        "/activity?workspace=demo&q=udp_unsupported&range=1h",
      ],
      [
        "IPv6 refusals in Activity",
        "/activity?workspace=demo&q=ipv6_unsupported&range=1h",
      ],
    ]);
  });
});
