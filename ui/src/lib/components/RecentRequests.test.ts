// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeAudit, connection } from "#lib/testing/fake-audit.ts";
import { stubApi } from "#lib/testing/stub-api.ts";

const audit = vi.hoisted(() => ({ api: null as unknown }));
vi.mock("#lib/api/client.ts", () => ({
  api: {
    GET: (...args: unknown[]) =>
      (audit.api as { GET: (...a: unknown[]) => unknown }).GET(...args),
  },
}));

import RecentRequests from "./RecentRequests.svelte";

let api: FakeAudit;

beforeEach(() => {
  api = new FakeAudit();
  audit.api = stubApi(api);
});
afterEach(cleanup);

describe("Recent requests", () => {
  it("lists the last five connections of this workspace, newest first, and links to its activity", async () => {
    for (let i = 1; i <= 7; i += 1) api.entries.push(connection(i));
    api.entries.push(
      connection(8, { workspace_id: "other", host: "elsewhere.example.com" }),
    );
    api.entries.push(connection(9, { decision: "deny", host: "bad.test" }));
    render(RecentRequests, { workspace: "demo" });
    const heading = await screen.findByRole("heading", {
      name: "Recent requests",
    });
    const region = heading.closest("section") as HTMLElement;
    await waitFor(() => expect(region.querySelectorAll("li")).toHaveLength(5));
    const items = [...region.querySelectorAll("li")];
    expect(items[0]).toHaveTextContent("bad.test");
    expect(items[0]).toHaveTextContent("Denied");
    expect(items[1]).toHaveTextContent("h7.example.com");
    expect(region).not.toHaveTextContent("elsewhere.example.com");
    expect(api.queries[0]).toMatchObject({
      workspace: "demo",
      type: "connection",
      limit: 5,
    });
    expect(screen.getByRole("link", { name: "All activity" })).toHaveAttribute(
      "href",
      "/activity?workspace=demo&range=all",
    );
  });

  it("says so when nothing has left the workspace", async () => {
    render(RecentRequests, { workspace: "demo" });
    expect(
      await screen.findByText("Nothing has left this workspace yet."),
    ).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "All activity" })).toBeVisible();
  });

  it("says so when the log cannot be read", async () => {
    api.down = true;
    render(RecentRequests, { workspace: "demo" });
    expect(
      await screen.findByText("Puddle couldn't read the recent requests."),
    ).toBeInTheDocument();
  });
});
