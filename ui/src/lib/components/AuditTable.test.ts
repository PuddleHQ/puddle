// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { connection } from "#lib/testing/fake-audit.ts";
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import AuditTable from "./AuditTable.svelte";

afterEach(cleanup);

const NOW = 1_000_000 + 5000 * 1000;

function many(count: number) {
  return Array.from({ length: count }, (_, i) => connection(count - i));
}

const body = () => document.querySelectorAll("tbody tr.row");

const refused = (rule: number) =>
  connection(1, {
    decision: "deny",
    reason: "request_rule",
    rule_id: null,
    request_rule: rule,
    method: "DELETE",
    path: "/repos/a/b",
  });

describe("AuditTable", () => {
  it("marks a company-network connection with a chip that says why, and no other", () => {
    render(AuditTable, {
      entries: [
        connection(2, { category: "company_network", signal: "vpn_route" }),
        connection(1),
      ],
      now: NOW,
    });
    const chips = screen.getAllByText("Company network");
    expect(chips).toHaveLength(1);
    expect(chips[0]).toHaveAttribute(
      "title",
      "Reached through a VPN connection.",
    );
  });
  it("links a refusing rule on method and path to its row on the Rules screen", () => {
    render(AuditTable, { entries: [refused(7)], now: NOW });
    const link = screen.getByRole("link", { name: "method and path rule 7" });
    expect(link).toHaveAttribute("href", "/rules?request-rule=7");
    expect(link.closest("td")).toHaveTextContent(
      "DELETE /repos/a/b · method and path rule 7",
    );
  });
  it("follows the link without opening the row's raw record", async () => {
    render(AuditTable, { entries: [refused(7)], now: NOW });
    const link = screen.getByRole("link", { name: "method and path rule 7" });
    link.addEventListener("click", (e) => e.preventDefault());
    await fireEvent.click(link);
    expect(document.querySelector("tr.detail")).toBeNull();
  });
  it("shows a deleted rule as plain text marked (deleted)", () => {
    render(AuditTable, {
      entries: [refused(7)],
      now: NOW,
      ruleGone: (id: number) => id === 7,
    } as never);
    expect(screen.queryByRole("link")).toBeNull();
    expect(document.querySelector("td.muted")).toHaveTextContent(
      "DELETE /repos/a/b · method and path rule 7 (deleted)",
    );
  });
  it("keeps a rule that still exists a link", () => {
    render(AuditTable, {
      entries: [refused(7)],
      now: NOW,
      ruleGone: () => false,
    } as never);
    expect(screen.getByRole("link")).toBeInTheDocument();
  });
  it("draws a table with the columns, one row per record, newest first", () => {
    render(AuditTable, { entries: many(3), now: NOW });
    expect(
      screen.getAllByRole("columnheader").map((h) => h.textContent?.trim()),
    ).toEqual([
      "Time",
      "Workspace",
      "Type",
      "Destination",
      "Outcome",
      "Detail",
    ]);
    expect(body()).toHaveLength(3);
    const first = within(body()[0] as HTMLElement);
    expect(
      first.getByText(
        (_, el) =>
          el?.classList.contains("host") === true &&
          el.textContent === "h3.example.com:443",
      ),
    ).toBeInTheDocument();
    expect(first.getByText("Allowed")).toBeInTheDocument();
    expect(first.getByText("demo")).toBeInTheDocument();
    expect(screen.getByRole("table")).toHaveAttribute("aria-rowcount", "4");
    expect(body()[1]).toHaveAttribute("aria-rowindex", "3");
  });
  it("says the row count is unknown while older records can still be loaded", () => {
    render(AuditTable, { entries: many(3), hasMore: true, now: NOW });
    expect(screen.getByRole("table")).toHaveAttribute("aria-rowcount", "-1");
  });
  it("shows Puddle for a record that is about no workspace", () => {
    render(AuditTable, {
      entries: [
        {
          id: 1,
          workspace_name: null,
          record: {
            type: "audit_trimmed",
            ts: 1,
            deleted_records: 5,
            oldest_ts_kept: null,
          },
        },
      ],
      now: NOW,
    });
    expect(screen.getByText("Puddle")).toBeInTheDocument();
    expect(screen.getByText("5 older records deleted")).toBeInTheDocument();
  });
  it("shows the kept name of a workspace that is gone, else its id, then (deleted); a listed one keeps its current name", () => {
    const status = workspaces.status;
    const list = workspaces.list;
    workspaces.status = "ready";
    workspaces.list = [workspace("live", { name: "Live now" })];
    try {
      render(AuditTable, {
        entries: [
          {
            ...connection(3, { workspace_id: "w-gone" }),
            workspace_name: "Old",
          },
          connection(2, { workspace_id: "w-bare" }),
          {
            ...connection(1, { workspace_id: "w-live" }),
            workspace_name: "Live then",
          },
        ],
        now: NOW,
      });
      const cells = [...body()].map((r) => r.children[1]?.textContent?.trim());
      expect(cells).toEqual(["Old (deleted)", "w-bare (deleted)", "Live now"]);
    } finally {
      workspaces.status = status;
      workspaces.list = list;
    }
  });
  it("draws only a window of a long list, with the rest as padding", () => {
    render(AuditTable, { entries: many(5000), now: NOW });
    const drawn = body().length;
    expect(drawn).toBeGreaterThan(10);
    expect(drawn).toBeLessThan(60);
    const pads = document.querySelectorAll<HTMLElement>("tr.pad");
    expect(pads).toHaveLength(1);
    expect(pads[0]?.style.height).toBe(`${(5000 - drawn) * 36}px`);
  });
  it("moves the window with the scroll and says whether the user is at the top", async () => {
    const onTop = vi.fn();
    render(AuditTable, { entries: many(5000), now: NOW, onTop });
    const region = screen.getByRole("region", { name: "Activity records" });
    region.scrollTop = 36 * 1000;
    await fireEvent.scroll(region);
    await waitFor(() =>
      expect(body()[0]?.getAttribute("data-id")).toBe(String(5000 - 992)),
    );
    expect(onTop).toHaveBeenLastCalledWith(false);
    expect(document.querySelectorAll("tr.pad")).toHaveLength(2);
    region.scrollTop = 0;
    await fireEvent.scroll(region);
    await waitFor(() => expect(onTop).toHaveBeenLastCalledWith(true));
  });
  it("tells the page once when the list leaves the top, however many scroll events come", async () => {
    const onTop = vi.fn();
    render(AuditTable, { entries: many(100), now: NOW, onTop });
    const region = screen.getByRole("region", { name: "Activity records" });
    region.scrollTop = 100;
    await fireEvent.scroll(region);
    await fireEvent.scroll(region);
    await fireEvent.scroll(region);
    expect(onTop).toHaveBeenCalledTimes(1);
    expect(onTop).toHaveBeenCalledWith(false);
  });
  it("asks for older records when the last rows are near, and only if there are some", async () => {
    const onNearEnd = vi.fn();
    const { rerender } = render(AuditTable, {
      entries: many(30),
      hasMore: false,
      now: NOW,
      onNearEnd,
    });
    expect(onNearEnd).not.toHaveBeenCalled();
    await rerender({ entries: many(30), hasMore: true, now: NOW, onNearEnd });
    await waitFor(() => expect(onNearEnd).toHaveBeenCalled());
  });
  it("does not ask while the end is far away", () => {
    const onNearEnd = vi.fn();
    render(AuditTable, {
      entries: many(5000),
      hasMore: true,
      now: NOW,
      onNearEnd,
    });
    expect(onNearEnd).not.toHaveBeenCalled();
  });
  it("opens a row to its raw record, as text, and closes it again", async () => {
    const evil = connection(1, { host: "<img src=x onerror=alert(1)>.test" });
    render(AuditTable, { entries: [evil, ...many(0)], now: NOW });
    const button = screen.getByRole("button", {
      name: /^Show the details of Connection at \d{2}:\d{2}/,
    });
    expect(button).toHaveAttribute("aria-expanded", "false");
    await fireEvent.click(button);
    expect(
      screen.getByRole("button", {
        name: /^Hide the details of Connection at \d{2}:\d{2}/,
      }),
    ).toHaveAttribute("aria-expanded", "true");
    expect(
      screen.getByText(/^(Allowed|Denied|Blocked|Waiting): <img src=x/),
    ).toBeInTheDocument();
    expect(screen.queryByLabelText("Raw record 1")).toBeNull();
    await fireEvent.click(
      screen.getByRole("button", { name: "Show raw record" }),
    );
    const raw = screen.getByLabelText("Raw record 1");
    expect(raw.textContent).toContain(
      '"host": "<img src=x onerror=alert(1)>.test"',
    );
    expect(raw.querySelector("img")).toBeNull();
    expect(document.querySelector("tr.detail")).not.toBeNull();
    await fireEvent.click(
      screen.getByRole("button", { name: /Hide the details of/ }),
    );
    expect(document.querySelector("tr.detail")).toBeNull();
  });
  it("says an opened row in words and offers a rule only for a refusal a rule could allow", async () => {
    const denied = connection(2, {
      host: "ads.test",
      decision: "deny",
      workspace_id: "w-shop",
    });
    render(AuditTable, { entries: [denied, connection(1)], now: NOW });
    await fireEvent.click(body()[0] as HTMLElement);
    expect(screen.getByText(/^Denied: ads\.test/)).toBeInTheDocument();
    expect(
      screen.getByRole("link", { name: "Make a rule from this" }),
    ).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/rules\?new-rule=ads\.test(&workspace=.+)?$/),
    );
    await fireEvent.click(body()[1] as HTMLElement);
    expect(
      screen.queryByRole("link", { name: "Make a rule from this" }),
    ).toBeNull();
  });
  it("does not toggle a row when the click ends a text selection", async () => {
    render(AuditTable, { entries: many(3), now: NOW });
    const spy = vi
      .spyOn(window, "getSelection")
      .mockReturnValue({ isCollapsed: false } as Selection);
    await fireEvent.click(body()[0] as HTMLElement);
    expect(document.querySelectorAll("tr.detail")).toHaveLength(0);
    spy.mockRestore();
    await fireEvent.click(body()[0] as HTMLElement);
    expect(document.querySelectorAll("tr.detail")).toHaveLength(1);
  });
  it("names the opened details only while open and gives the detail row no row index", async () => {
    render(AuditTable, { entries: many(3), now: NOW });
    const button = screen.getAllByRole("button", {
      name: /^Show the details/,
    })[0] as HTMLElement;
    expect(button).not.toHaveAttribute("aria-controls");
    await fireEvent.click(button);
    expect(
      screen.getByRole("button", { name: /^Hide the details/ }),
    ).toHaveAttribute("aria-controls", "raw-3");
    expect(document.querySelector("tr.detail")).not.toHaveAttribute(
      "aria-rowindex",
    );
  });
  it("opens one row at a time, from a click anywhere on the row too", async () => {
    render(AuditTable, { entries: many(3), now: NOW });
    await fireEvent.click(body()[0] as HTMLElement);
    expect(document.querySelectorAll("tr.detail")).toHaveLength(1);
    await fireEvent.click(body()[1] as HTMLElement);
    expect(document.querySelectorAll("tr.detail")).toHaveLength(1);
    expect(document.getElementById("raw-2")).not.toBeNull();
  });
  it("keeps a row open when records arrive above it", async () => {
    const { rerender } = render(AuditTable, { entries: many(3), now: NOW });
    await fireEvent.click(body()[0] as HTMLElement);
    await rerender({ entries: [connection(9), ...many(3)], now: NOW });
    expect(document.getElementById("raw-3")).not.toBeNull();
    expect(body()).toHaveLength(4);
  });
  it("scrolls back to the top with a row open", async () => {
    const onTop = vi.fn();
    const { component } = render(AuditTable, {
      entries: many(200),
      now: NOW,
      onTop,
    });
    await fireEvent.click(body()[2] as HTMLElement);
    const region = screen.getByRole("region", { name: "Activity records" });
    region.scrollTop = 500;
    await fireEvent.scroll(region);
    await waitFor(() => expect(onTop).toHaveBeenLastCalledWith(false));
    component.scrollToTop();
    expect(onTop).toHaveBeenLastCalledWith(true);
    expect(region.scrollTop).toBe(0);
  });

  it("marks a record's first cell with the colour of its workspace", () => {
    const status = workspaces.status;
    const list = workspaces.list;
    workspaces.status = "ready";
    workspaces.list = [workspace("live", { accent: "pink" })];
    try {
      render(AuditTable, {
        entries: [
          connection(2, { workspace_id: "w-live" }),
          connection(1, { workspace_id: "w-other" }),
        ],
        now: NOW,
      });
      const [marked, plain] = [...body()].map((r) => r.children[0]);
      expect(marked).toHaveClass("ws-accented");
      expect(marked?.getAttribute("style")).toContain("--ws-colour-pink");
      expect(plain).not.toHaveClass("ws-accented");
    } finally {
      workspaces.status = status;
      workspaces.list = list;
    }
  });
});
