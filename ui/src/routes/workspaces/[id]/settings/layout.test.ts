// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

const url = vi.hoisted(() => ({ pathname: "/workspaces/w-demo/settings" }));
vi.mock("$app/state", () => ({
  page: {
    get url() {
      return new URL(`http://127.0.0.1${url.pathname}`);
    },
    get params() {
      return { id: "w-demo" };
    },
  },
}));

import Layout from "./+layout.svelte";

afterEach(cleanup);

function list() {
  return within(screen.getByRole("navigation", { name: "Workspace settings" }));
}

describe("the list beside the settings pages", () => {
  it("names the seven pages and marks the table as current on the Settings address", () => {
    url.pathname = "/workspaces/w-demo/settings";
    render(Layout, { children: (() => {}) as never });
    expect(
      list()
        .getAllByRole("link")
        .map((l) => l.textContent),
    ).toEqual([
      "General",
      "Credentials",
      "Editor",
      "Environment",
      "Shell init",
      "SSH agent",
      "Ports",
    ]);
    expect(list().getByRole("link", { name: "General" })).toHaveAttribute(
      "aria-current",
      "page",
    );
    expect(list().getByRole("link", { name: "Ports" })).toHaveAttribute(
      "href",
      "/workspaces/w-demo/settings/ports",
    );
  });

  it("marks the page it is on", () => {
    url.pathname = "/workspaces/w-demo/settings/shell-init";
    render(Layout, { children: (() => {}) as never });
    expect(list().getByRole("link", { name: "Shell init" })).toHaveAttribute(
      "aria-current",
      "page",
    );
    expect(list().getByRole("link", { name: "General" })).not.toHaveAttribute(
      "aria-current",
    );
  });
});

describe("the search above the list", () => {
  const box = () =>
    screen.getByRole("searchbox", { name: "Search this workspace's settings" });

  it("shows the list until something is typed", () => {
    url.pathname = "/workspaces/w-demo/settings";
    render(Layout, { children: (() => {}) as never });
    expect(list().getAllByRole("link")).toHaveLength(7);
    expect(screen.queryByRole("region", { name: "Search results" })).toBeNull();
  });

  it("lists what matches with its page, links to the setting, and clears when one is followed", async () => {
    url.pathname = "/workspaces/w-demo/settings";
    render(Layout, { children: (() => {}) as never });
    await fireEvent.input(box(), { target: { value: "vpn" } });
    expect(screen.queryByRole("navigation")).toBeNull();
    const hit = within(
      screen.getByRole("region", { name: "Search results" }),
    ).getByRole("link", { name: /^Company network/ });
    expect(hit).toHaveAttribute(
      "href",
      "/workspaces/w-demo/network#ws-local-company_network",
    );
    expect(hit).toHaveTextContent("Network");
    await fireEvent.click(hit);
    expect((box() as HTMLInputElement).value).toBe("");
  });

  it("says when nothing matches", async () => {
    url.pathname = "/workspaces/w-demo/settings";
    render(Layout, { children: (() => {}) as never });
    await fireEvent.input(box(), { target: { value: "zzz" } });
    expect(screen.getByText('No setting matches "zzz".')).toBeInTheDocument();
  });
});
