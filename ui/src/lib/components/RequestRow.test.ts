// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { request } from "#lib/testing/fake-inbox.ts";
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { workspace } from "#lib/testing/fake-workspaces.ts";
import RequestRow from "./RequestRow.svelte";
import { ruleSets } from "#lib/stores/rule-sets.svelte.ts";
import { builtIn } from "#lib/testing/fake-rule-sets.ts";

afterEach(() => {
  cleanup();
  ruleSets.sets = [];
});

const now = 1_000_000 + 5 * 60_000;

function mount(
  over: Record<string, unknown> = {},
  req = request(1, { attempts: 3, port: 8443 }),
) {
  const onDecide = vi.fn();
  const onFocusRow = vi.fn();
  const onMore = vi.fn();
  render(RequestRow, {
    props: {
      row: { request: req, domain: "example.com" },
      now,
      onDecide,
      onMore,
      onFocusRow,
      ...over,
    },
  } as never);
  return { onDecide, onMore, onFocusRow };
}

describe("RequestRow", () => {
  it("suggests an off built-in set that holds the host, and nothing once it is on", () => {
    const set = builtIn("h1", {
      name: "Rust toolchain",
      entries: [{ ...builtIn("x").entries[0]!, pattern: "h1.example.com" }],
    });
    ruleSets.sets = [set];
    mount();
    const li = screen.getByRole("listitem");
    expect(li).toHaveTextContent(/The rule set Rust toolchain is off/);
    expect(li).toHaveTextContent(
      "Switching it on allows every host in that set at once.",
    );
    expect(
      screen.getByRole("link", { name: "Rust toolchain" }),
    ).toHaveAttribute("href", "/rules");
    cleanup();
    ruleSets.sets = [{ ...set, global: true }];
    mount();
    expect(screen.getByRole("listitem")).not.toHaveTextContent("rule set");
  });

  it("names what an editor's request is for after the host, and nothing for another host", () => {
    mount(
      {},
      request(1, {
        host: "update.code.visualstudio.com",
        purpose: "VS Code server download",
      }),
    );
    expect(document.querySelector(".dest")).toHaveTextContent(
      "update.code.visualstudio.com",
    );
    expect(document.querySelector(".purpose")).toHaveTextContent(
      /^VS Code server download$/,
    );
    cleanup();
    mount();
    expect(document.querySelector(".purpose")).toBeNull();
  });

  it("shows host:port, the workspace by name, tries and the last time, without a 'Workspace' label", () => {
    mount(
      {},
      request(1, {
        attempts: 3,
        port: 8443,
        last_seen: 1_000_000 + 4 * 60_000,
      }),
    );
    const li = screen.getByRole("listitem");
    expect(li).toHaveTextContent("h1.example.com:8443");
    expect(li).toHaveTextContent(/demo · 3 tries, last 1 minute ago/);
    expect(li).not.toHaveTextContent("Workspace");
    expect(li).not.toHaveTextContent("Last seen");
    expect(li).not.toHaveTextContent("attempt");
  });

  it("names the program that asked next to the workspace, as text", () => {
    mount({}, request(1, { attempts: 3, program: "pip" }));
    expect(screen.getByRole("listitem")).toHaveTextContent(
      /demo \(pip\) · 3 tries/,
    );
  });

  it("shows a guest-supplied program as text, never as markup", () => {
    mount({}, request(1, { program: "<img src=x onerror=alert(1)>" }));
    const li = screen.getByRole("listitem");
    expect(li.querySelector("img")).toBeNull();
    expect(li).toHaveTextContent("(<img src=x onerror=alert(1)>)");
  });

  it("shows no program text when none is known", () => {
    mount({}, request(1, { attempts: 3, program: null }));
    const li = screen.getByRole("listitem");
    expect(li.querySelector(".program")).toBeNull();
    expect(li).toHaveTextContent(/demo · 3 tries/);
  });

  it("adds when it first asked only when that differs from the last time", () => {
    mount(
      {},
      request(1, {
        attempts: 3,
        first_seen: 1_000_000 - 2 * 3_600_000,
        last_seen: 1_000_000 + 4 * 60_000,
      }),
    );
    expect(screen.getByRole("listitem")).toHaveTextContent(
      /3 tries, last 1 minute ago, first 2 hours ago/,
    );
    expect(document.querySelectorAll("time")).toHaveLength(2);
  });

  it("says the time once when the tries all fell in the same minute", () => {
    mount({}, request(1, { attempts: 4, last_seen: 1_000_000 }));
    const li = screen.getByRole("listitem");
    expect(li).toHaveTextContent(/4 tries, last 5 minutes ago/);
    expect(li).not.toHaveTextContent("first");
    expect(li.querySelectorAll("time")).toHaveLength(1);
  });

  it("labels a name lookup (port 0) instead of showing host:0", () => {
    mount({}, request(1, { host: "cluster.example.com", port: 0 }));
    const li = screen.getByRole("listitem");
    expect(li).toHaveTextContent("cluster.example.com");
    expect(li).toHaveTextContent("name lookup (SRV)");
    expect(li).not.toHaveTextContent(":0");
  });

  it("says '1 try' and a single time for a request seen once", () => {
    mount({}, request(1));
    const li = screen.getByRole("listitem");
    expect(li).toHaveTextContent(/demo · 1 try, 5 minutes ago/);
    expect(li.querySelectorAll("time")).toHaveLength(1);
  });

  it("shows an untrusted host as text, never as markup", () => {
    mount(
      {},
      request(1, { host: '<img src=x onerror="alert(1)">.example.com' }),
    );
    expect(document.querySelector("img")).toBeNull();
    expect(screen.getByRole("listitem")).toHaveTextContent(
      '<img src=x onerror="alert(1)">.example.com',
    );
  });

  it("marks the current row and reports focus on it", async () => {
    const { onFocusRow } = mount({ current: true });
    const li = screen.getByRole("listitem");
    expect(li).toHaveAttribute("aria-current", "true");
    await fireEvent.focusIn(screen.getByRole("button", { name: /^Allow/ }));
    expect(onFocusRow).toHaveBeenCalledOnce();
  });

  it("is not marked current by default", () => {
    mount();
    expect(screen.getByRole("listitem")).not.toHaveAttribute("aria-current");
  });

  it("passes the more-choices button up with its row", async () => {
    const { onMore } = mount();
    await fireEvent.click(
      screen.getByRole("button", { name: /^More choices/ }),
    );
    expect(onMore).toHaveBeenCalledWith(
      expect.objectContaining({ request: expect.objectContaining({ id: 1 }) }),
      expect.any(HTMLElement),
    );
  });

  it("passes a decision up with its row", async () => {
    const { onDecide } = mount();
    await fireEvent.click(screen.getByRole("button", { name: /^Deny/ }));
    expect(onDecide).toHaveBeenCalledWith(
      expect.objectContaining({ request: expect.objectContaining({ id: 1 }) }),
      expect.objectContaining({ effect: "deny", scope: "workspace" }),
    );
  });

  it("names the toggle that blocks a local destination, links to it, and offers only Deny", () => {
    mount({ blockedBy: "private" }, request(2, { host: "192.168.1.10" }));
    expect(screen.queryByRole("button", { name: /^Allow/ })).toBeNull();
    expect(screen.getByRole("button", { name: /^Deny/ })).toBeInTheDocument();
    const note = screen.getByText(/can't be approved yet/, { exact: false });
    expect(note).toHaveTextContent("Private networks");
    expect(
      screen.getByRole("link", { name: "Private networks" }),
    ).toHaveAttribute("href", "/settings/network#local-destinations");
  });

  it("says a company-network destination is on the company network, why, and opens that workspace's switch", () => {
    mount(
      { blockedBy: "company_network" },
      request(3, {
        host: "100.64.3.7",
        workspace: "demo",
        blocked_by: "company_network",
        company_signal: "dns_suffix",
      }),
    );
    const note = screen
      .getByText("on your company network")
      .closest("p") as HTMLElement;
    expect(note).toHaveTextContent(
      "its name ends in one of your company's DNS suffixes",
    );
    expect(note).toHaveTextContent("can't be approved yet");
    expect(screen.queryByRole("button", { name: /^Allow/ })).toBeNull();
    expect(
      screen.getByRole("link", { name: "Open the company network switch" }),
    ).toHaveAttribute("href", "/workspaces/demo/network#local-destinations");
  });

  it("still says it is on the company network when the signal is one this version doesn't know", () => {
    mount(
      { blockedBy: "company_network" },
      request(3, { host: "100.64.3.7", company_signal: "later" as never }),
    );
    const note = screen
      .getByText("on your company network")
      .closest("p") as HTMLElement;
    expect(note).toHaveTextContent(/on your company network\. Company network/);
  });

  it("offers Allow for a local destination whose toggle is on, with no subdomain choice", () => {
    mount({ blockedBy: null }, request(2, { host: "192.168.1.10" }));
    expect(screen.getByRole("button", { name: /^Allow/ })).toBeInTheDocument();
    expect(screen.queryByText(/switched off/)).toBeNull();
  });

  it("carries the colour of the workspace that asked", () => {
    const list = workspaces.list;
    workspaces.list = [workspace("demo", { id: "demo", accent: "orange" })];
    try {
      mount({}, request(1, { workspace: "demo" }));
      const li = screen.getByRole("listitem");
      expect(li).toHaveClass("ws-accented");
      expect(li.getAttribute("style")).toContain("--ws-colour-orange");
      cleanup();
      mount({}, request(2, { workspace: "unlisted" }));
      expect(screen.getByRole("listitem")).not.toHaveClass("ws-accented");
    } finally {
      workspaces.list = list;
    }
  });
});
