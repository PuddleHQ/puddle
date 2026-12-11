// SPDX-License-Identifier: AGPL-3.0-or-later
import { fireEvent, screen, within } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";

vi.mock("$app/state", () => ({
  page: {
    get url() {
      return new URL(window.location.href);
    },
  },
}));
vi.mock("#lib/stores/rule-sets.svelte.ts", async (original) =>
  (await import("./inbox-harness.ts")).ruleSetsMock(await original()),
);
vi.mock("#lib/stores/ssh-agent-asks.svelte.ts", async (original) =>
  (await import("./inbox-harness.ts")).sshAgentAsksMock(await original()),
);
vi.mock("#lib/stores/pending.svelte.ts", async (original) =>
  (await import("./inbox-harness.ts")).pendingMock(await original()),
);

import { h } from "./inbox-harness.ts";
import { installReset, press, ready, seed } from "./inbox-setup.ts";

const { inbox, request } = h;
installReset();

const SECRET = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";

const panel = (host: string) =>
  screen.findByRole("region", { name: `Details of the request for ${host}` });
const chevron = (host: string) =>
  screen.getByRole("button", { name: `Show the details of ${host}` });

describe("the Inbox row detail", () => {
  it("lists plain HTTP requests with their paths, newest first, hiding a token-like run", async () => {
    seed();
    inbox.open[0] = {
      ...inbox.open[0]!,
      request: request(1, {
        host: "a.example.com",
        attempts: 4,
        program: "curl",
        first_seen: 3_000,
        last_seen: 5_000,
      }),
    };
    inbox.requestLists[1] = {
      groups: [
        {
          method: "GET",
          path: `/bot${SECRET}/send`,
          path_truncated: false,
          count: 3,
          last_ts: 5_000,
        },
        {
          method: "POST",
          path: "/v1/chat",
          path_truncated: true,
          count: 1,
          last_ts: 4_000,
        },
      ],
      more: 2,
    };
    await ready();
    await fireEvent.click(chevron("a.example.com"));
    const detail = await panel("a.example.com");
    expect(within(detail).getByTestId("detail-summary").textContent).toMatch(
      /asked for a\.example\.com:443\s+4\s+times/,
    );
    expect(within(detail).getByTestId("detail-summary").textContent).toMatch(
      /^\s*Workspace\s+\S+, program curl, asked for a\.example\.com:443/,
    );
    expect(within(detail).getByText("curl")).toHaveAttribute(
      "title",
      "The program that asked, as the guest named it",
    );
    expect(await within(detail).findByText("GET /…/send")).toBeVisible();
    expect(detail).not.toHaveTextContent(SECRET);
    expect(detail).toHaveTextContent("×3");
    expect(detail).toHaveTextContent("POST /v1/chat");
    expect(detail).toHaveTextContent("(cut by Puddle)");
    expect(detail).toHaveTextContent("and 2 more");
    expect(detail).toHaveTextContent(
      "Headers, query strings and bodies are never recorded",
    );
    await fireEvent.click(
      within(detail).getByRole("button", { name: "Show hidden part" }),
    );
    expect(detail).toHaveTextContent(`GET /bot${SECRET}/send`);
  });

  it("cuts a long path and shows it in full on request", async () => {
    seed();
    const long = `/${"a/".repeat(100)}end`;
    inbox.requestLists[1] = {
      groups: [
        {
          method: "GET",
          path: long,
          path_truncated: false,
          count: 1,
          last_ts: 1,
        },
      ],
      more: 0,
    };
    await ready();
    await fireEvent.click(chevron("a.example.com"));
    const detail = await panel("a.example.com");
    await within(detail).findByText(/^GET \/a\/a\//);
    expect(detail).not.toHaveTextContent("end");
    await fireEvent.click(
      within(detail).getByRole("button", { name: "Show full" }),
    );
    expect(detail).toHaveTextContent("end");
  });

  it("says an HTTPS connection has no path and why", async () => {
    seed();
    inbox.requestLists[1] = {
      groups: [
        {
          method: null,
          path: null,
          path_truncated: false,
          count: 2,
          last_ts: 1,
        },
      ],
      more: 0,
    };
    await ready();
    await fireEvent.click(chevron("a.example.com"));
    const detail = await panel("a.example.com");
    expect(
      await within(detail).findByText(/HTTPS connection to/),
    ).toBeVisible();
    expect(detail).toHaveTextContent(
      "Puddle saw the address only: the request was encrypted and Puddle could not read it",
    );
  });

  it("shows the raw record only behind its toggle", async () => {
    seed();
    await ready();
    await fireEvent.click(chevron("a.example.com"));
    const detail = await panel("a.example.com");
    expect(within(detail).queryByTestId("detail-raw")).toBeNull();
    await fireEvent.click(
      within(detail).getByRole("button", { name: "Show raw record" }),
    );
    expect(within(detail).getByTestId("detail-raw")).toHaveTextContent(
      '"host": "a.example.com"',
    );
    await fireEvent.click(
      within(detail).getByRole("button", { name: "Hide raw record" }),
    );
    expect(within(detail).queryByTestId("detail-raw")).toBeNull();
  });

  it("opens with the chevron and closes with it, and keeps the other rows where they are", async () => {
    seed();
    await ready();
    const before = [...document.querySelectorAll("li.req")].map(
      (el) => (el as HTMLElement).dataset["requestId"],
    );
    await fireEvent.click(chevron("a.example.com"));
    await panel("a.example.com");
    expect(
      [...document.querySelectorAll("li.req")].map(
        (el) => (el as HTMLElement).dataset["requestId"],
      ),
    ).toEqual(before);
    await fireEvent.click(
      screen.getByRole("button", { name: "Hide the details of a.example.com" }),
    );
    expect(screen.queryByRole("region", { name: /^Details of/ })).toBeNull();
  });

  it("keeps Enter for the choices and ignores the arrows inside a button", async () => {
    seed();
    await ready();
    const button = chevron("b.example.com");
    await press("ArrowRight", button);
    expect(screen.queryByRole("region", { name: /^Details of/ })).toBeNull();
    await press("ArrowRight");
    await panel("a.example.com");
  });

  it("says when the list can't be read, and still shows the facts", async () => {
    seed();
    inbox.requestsStatus = 500;
    await ready();
    await fireEvent.click(chevron("a.example.com"));
    const detail = await panel("a.example.com");
    expect(await within(detail).findByRole("status")).toBeVisible();
    expect(within(detail).getByTestId("detail-summary")).toBeVisible();
  });

  it("says an exact-only request needs an exact allow", async () => {
    seed();
    inbox.open[0] = {
      ...inbox.open[0]!,
      request: request(1, { host: "a.example.com", exact_only: true }),
    };
    await ready();
    await fireEvent.click(chevron("a.example.com"));
    expect(await panel("a.example.com")).toHaveTextContent(
      "only an exact allow works",
    );
  });

  it("names why a blocked request waits", async () => {
    seed();
    inbox.add(
      request(7, { host: "192.168.1.5", blocked_by: "private" }),
      "192.168.1.5",
    );
    await ready();
    await fireEvent.click(chevron("192.168.1.5"));
    const detail = await panel("192.168.1.5");
    expect(detail).toHaveTextContent(
      "Private networks destinations are switched off, so it can't be approved yet.",
    );
  });
});
