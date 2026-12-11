// SPDX-License-Identifier: AGPL-3.0-or-later
// The frame of Settings: the list of pages, the search, and the states before the settings load.
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = await vi.hoisted(async () => {
  const mod = await import("#lib/testing/fake-settings.ts");
  return new mod.FakeSettings();
});
vi.mock("#lib/api/client.ts", () => ({ api }));
const location = vi.hoisted(() => ({ path: "/settings/notifications" }));
const nav = vi.hoisted(() => ({ goto: vi.fn() }));
vi.mock("$app/navigation", () => ({ goto: nav.goto }));
vi.mock("$app/state", () => ({
  page: {
    get url() {
      return new URL(`http://127.0.0.1${location.path}`);
    },
    status: 200,
    error: null,
  },
}));

import { PAGES, SETTINGS } from "#lib/settings/pages.ts";
import { globalSettings } from "#lib/stores/global-settings.svelte.ts";
import SettingsHost from "#lib/testing/SettingsHost.svelte";
import Appearance from "./appearance/+page.svelte";
import Credentials from "./credentials/+page.svelte";
import Editor from "./editor/+page.svelte";
import EditorServer from "./editor-server/+page.svelte";
import Environment from "./environment/+page.svelte";
import Git from "./git/+page.svelte";
import Network from "./network/+page.svelte";
import Notifications from "./notifications/+page.svelte";
import ThisComputer from "./this-computer/+page.svelte";
import Workspaces from "./workspaces/+page.svelte";

const BY_PAGE = {
  appearance: Appearance,
  notifications: Notifications,
  "this-computer": ThisComputer,
  workspaces: Workspaces,
  editor: Editor,
  network: Network,
  credentials: Credentials,
  environment: Environment,
  "editor-server": EditorServer,
  git: Git,
} as const;

beforeEach(() => {
  api.reset();
  location.path = "/settings/notifications";
  globalSettings.view = null;
  globalSettings.consents = null;
  globalSettings.status = "loading";
  globalSettings.reason = null;
  localStorage.clear();
});
afterEach(cleanup);

const open = async (pages: (typeof BY_PAGE)[keyof typeof BY_PAGE][]) => {
  render(SettingsHost, { props: { pages } });
  await screen.findByRole("navigation", { name: "Settings pages" });
};

describe("the list of pages", () => {
  it("lists the ten pages under three headings and marks the one that is open", async () => {
    await open([Notifications]);
    const nav = screen.getByRole("navigation", { name: "Settings pages" });
    const links = within(nav).getAllByRole("link");
    expect(links.map((l) => l.textContent)).toEqual([
      "Appearance",
      "Notifications",
      "This computer",
      "Resources and access",
      "Editor",
      "Network",
      "Logins and credentials",
      "Limits and environment",
      "Editor server",
      "Git and SSH",
    ]);
    expect(
      Array.from(nav.querySelectorAll(".heading")).map((h) => h.textContent),
    ).toEqual([
      "Puddle",
      "Defaults for new workspaces",
      "Rules for all workspaces",
    ]);
    expect(links.map((l) => l.getAttribute("href"))).toEqual(
      PAGES.map((p) => p.href),
    );
    expect(
      within(nav).getByRole("link", { name: "Notifications" }),
    ).toHaveAttribute("aria-current", "page");
    expect(
      within(nav).getByRole("link", { name: "Network" }),
    ).not.toHaveAttribute("aria-current");
  });

  it("shows one page at a time with its own heading and has no page-wide Save bar", async () => {
    await open([Notifications]);
    expect(screen.getAllByRole("heading", { level: 1 })).toHaveLength(1);
    expect(
      screen.getByRole("heading", { level: 2, name: "Notifications" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Appearance" })).toBeNull();
    expect(screen.queryByRole("group", { name: "Save settings" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Discard" })).toBeNull();
  });
});

describe("the kind of the open page", () => {
  it("opens each page with one sentence naming who its settings reach", async () => {
    location.path = "/settings/appearance";
    await open([Appearance]);
    expect(
      screen.getByText(/About Puddle on this computer\. No workspace sees/),
    ).toBeInTheDocument();
    cleanup();
    location.path = "/settings/editor";
    await open([Editor]);
    expect(
      screen.getByText(/Starting values for workspaces you create/),
    ).toBeInTheDocument();
    cleanup();
    location.path = "/settings/git";
    await open([Git]);
    expect(
      screen.getByText(
        /Apply to every workspace, including the ones that exist/,
      ),
    ).toBeInTheDocument();
  });

  it("shows no sentence on a path that is no page", async () => {
    location.path = "/settings/nowhere";
    await open([Appearance]);
    expect(screen.queryByText(/About Puddle on this computer/)).toBeNull();
  });
});

describe("old links to a setting that moved", () => {
  it("follows the setting to its new page, replacing the old entry", async () => {
    location.path = "/settings/editor#set-zoom";
    await open([Editor]);
    expect(nav.goto).toHaveBeenCalledWith("/settings/this-computer#set-zoom", {
      replaceState: true,
    });
  });

  it("stays where it is for a setting on the open page", async () => {
    nav.goto.mockClear();
    location.path = "/settings/editor#set-editor-theme";
    await open([Editor]);
    expect(nav.goto).not.toHaveBeenCalled();
  });
});

describe("the search", () => {
  it("lists the settings that match, each opening its page at the setting", async () => {
    await open([Notifications]);
    await fireEvent.input(
      screen.getByRole("searchbox", { name: "Search settings" }),
      { target: { value: "zoom" } },
    );
    const results = screen.getByRole("region", { name: "Search results" });
    const link = within(results).getByRole("link", { name: /Zoom shortcuts/ });
    expect(link).toHaveAttribute("href", "/settings/this-computer#set-zoom");
    expect(link).toHaveTextContent("Puddle: This computer");
    expect(
      screen.queryByRole("navigation", { name: "Settings pages" }),
    ).toBeNull();
  });

  it("says when nothing matches, and the list comes back when the search is cleared", async () => {
    await open([Notifications]);
    const box = screen.getByRole("searchbox", { name: "Search settings" });
    await fireEvent.input(box, { target: { value: "zzzz" } });
    expect(screen.getByText(/No setting matches "zzzz"/)).toBeInTheDocument();
    await fireEvent.input(box, { target: { value: "" } });
    expect(
      screen.getByRole("navigation", { name: "Settings pages" }),
    ).toBeInTheDocument();
  });

  it("clears itself when a result is chosen", async () => {
    await open([Notifications]);
    const box = screen.getByRole("searchbox", {
      name: "Search settings",
    }) as HTMLInputElement;
    await fireEvent.input(box, { target: { value: "sound" } });
    await fireEvent.click(screen.getByRole("link", { name: /^Sound/ }));
    expect(box.value).toBe("");
  });
});

describe("every setting is reachable by search", () => {
  it("has every row of a page in the search", async () => {
    await open(Object.values(BY_PAGE));
    await screen.findByLabelText("Which hosts to decrypt");
    const indexed = new Set(SETTINGS.map((s) => s.id));
    // A row inside a card the search already names (the days of the Activity log) is found by it.
    const inIndexed = (el: Element) =>
      Array.from(document.querySelectorAll("[id]")).some(
        (other) => indexed.has(other.id) && other !== el && other.contains(el),
      );
    const unlisted = Array.from(document.querySelectorAll(".content .row"))
      .filter((row) => !inIndexed(row))
      .map((row) => row.id || row.querySelector("label")?.getAttribute("for"))
      .filter((id): id is string => !!id && !indexed.has(id));
    expect(unlisted).toEqual([]);
  });

  it("has each searchable setting on its page, under the id the search links to", async () => {
    const pages = Object.values(BY_PAGE);
    await open(pages);
    // These rows come from their own request.
    await screen.findByLabelText("Which hosts to decrypt");
    // Shown only while Microsoft's server is chosen, or once it was accepted.
    const conditional = new Set(["set-ms-telemetry"]);
    const missing = SETTINGS.filter(
      (s) => !conditional.has(s.id) && document.getElementById(s.id) === null,
    ).map((s) => `${s.page}#${s.id}`);
    expect(missing).toEqual([]);
  });
});

describe("landing on a setting", () => {
  it("focuses the control a link names, and does not pull focus back after a save", async () => {
    location.path = "/settings/notifications#set-sound";
    await open([Notifications]);
    await vi.waitFor(() =>
      expect(document.activeElement).toBe(document.getElementById("set-sound")),
    );
    const other = document.getElementById("set-badge") as HTMLElement;
    other.focus();
    globalSettings.view = structuredClone(globalSettings.view);
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(document.activeElement).toBe(other);
  });

  it("leaves focus alone for a hash that is no setting", async () => {
    location.path = "/settings/notifications#elsewhere";
    await open([Notifications]);
    expect(document.activeElement).toBe(document.body);
  });
});

describe("before the settings load", () => {
  it("says when the settings can't be read, and when a newer Puddle wrote them", async () => {
    api.down = true;
    render(SettingsHost, { props: { pages: [Appearance] } });
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Couldn't read Puddle's settings.",
    );
    cleanup();
    api.down = false;
    globalSettings.status = "loading";
    api.refuse.set("GET /api/settings", {
      status: 409,
      error: "newer_settings",
      message: "newer",
    });
    render(SettingsHost, { props: { pages: [Appearance] } });
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /newer Puddle\. Update Puddle/,
    );
  });

  it("shows why the settings can't be read when the API says", async () => {
    api.refuse.set("GET /api/settings", {
      status: 409,
      error: "settings_unreadable",
      message:
        "Puddle cannot read the global settings: global settings must be an object",
    });
    render(SettingsHost, { props: { pages: [Appearance] } });
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("global settings must be an object");
  });

  it("lists the stored fields it doesn't know, and nothing when there are none", async () => {
    await open([Appearance]);
    expect(screen.queryByText(/fields this Puddle doesn't know/)).toBeNull();
    cleanup();
    globalSettings.view = null;
    globalSettings.status = "loading";
    api.unknown = ["workspace_defaults.memry", "color"];
    await open([Appearance]);
    expect(
      screen.getByText(/fields this Puddle doesn't know/),
    ).toHaveTextContent("workspace_defaults.memry, color");
  });
});

describe("a page outside the frame", () => {
  it("refuses to render, because its rows could not report what they saved", () => {
    expect(() => render(Notifications)).toThrow(
      "This page must be shown inside Settings.",
    );
  });
});
