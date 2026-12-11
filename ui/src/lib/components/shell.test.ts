// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/svelte";
import { flushSync } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const url = vi.hoisted(() => ({ pathname: "/inbox" }));
vi.mock("$app/state", () => ({
  page: {
    get url() {
      return new URL(`http://127.0.0.1${url.pathname}`);
    },
    status: 404,
    error: null,
  },
}));

const live = vi.hoisted(() => ({
  pending: 0,
  asks: 0,
  get open() {
    return this.pending + this.asks;
  },
  problem: null as null | "unauthorized" | "unreachable" | "failing",
  problemDetail: null as string | null,
  streamError: null as string | null,
  streamRefusal: null as null | { reason: string; advice: string },
  stream: "connected" as string,
  start: vi.fn(() => () => undefined),
  subscribe: vi.fn(() => () => undefined),
  reopenStream: vi.fn(),
}));
vi.mock("#lib/stores/live.svelte.ts", () => ({ live }));

const health = vi.hoisted(() => ({
  report: null,
  start: vi.fn(() => () => undefined),
}));
vi.mock("#lib/stores/network-health.svelte.ts", () => ({
  networkHealth: health,
}));

const admin = vi.hoisted(() => ({
  available: false,
  probe: vi.fn(async () => undefined),
}));
vi.mock("#lib/stores/admin.svelte.ts", () => ({ admin }));

import Layout from "../../routes/+layout.svelte";
import ErrorPage from "../../routes/+error.svelte";
import { ssr, prerender } from "../../routes/+layout.ts";
import Sidebar from "./Sidebar.svelte";
import { theme } from "../theme/theme.svelte.ts";
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { session } from "#lib/session/session.svelte.ts";
import { about } from "#lib/stores/about.svelte.ts";

beforeEach(() => {
  url.pathname = "/inbox";
  live.pending = 0;
  live.problem = null;
  live.problemDetail = null;
  live.streamError = null;
  live.streamRefusal = null;
  live.stream = "connected";
  live.start.mockClear();
  live.subscribe.mockClear();
  live.reopenStream.mockClear();
  health.start.mockClear();
  // The desktop window: the shell hands the page its token, so there is nothing to sign in to.
  (globalThis as { __PUDDLE__?: unknown }).__PUDDLE__ = { token: "shell" };
  session.mode = "local";
  about.version = null;
  about.commit = null;
  vi.spyOn(about, "load").mockResolvedValue();
  admin.available = false;
  admin.probe.mockClear();
  localStorage.clear();
  workspaces.status = "loading";
  workspaces.list = [];
  delete document.documentElement.dataset["theme"];
  // The theme is one object for the whole file: read the (now empty) storage so every test starts on "system".
  theme.init();
});
afterEach(() => {
  vi.restoreAllMocks();
  cleanup();
  delete (globalThis as { __PUDDLE__?: unknown }).__PUDDLE__;
});

describe("Sidebar", () => {
  it("lists the sections an owner of a single-user Puddle sees and marks the current one", () => {
    url.pathname = "/rules/abc";
    render(Sidebar);
    const links = within(
      screen.getByRole("navigation", { name: "Main" }),
    ).getAllByRole("link");
    expect(links.map((l) => l.textContent?.trim())).toEqual([
      "Workspaces",
      "Inbox",
      "Rules",
      "Activity",
      "Identities",
      "Settings",
    ]);
    expect(screen.getByRole("link", { name: "Rules" })).toHaveAttribute(
      "aria-current",
      "page",
    );
    expect(screen.getByRole("link", { name: "Inbox" })).not.toHaveAttribute(
      "aria-current",
    );
    expect(
      screen.getByRole("navigation", { name: "Main" }),
    ).toBeInTheDocument();
  });

  it("lists Admin last, only where the server has an admin screen for the viewer", () => {
    admin.available = true;
    url.pathname = "/admin";
    render(Sidebar);
    const links = within(screen.getByRole("navigation", { name: "Main" }))
      .getAllByRole("link")
      .map((l) => l.textContent?.trim());
    expect(links.at(-1)).toBe("Admin");
    expect(screen.getByRole("link", { name: "Admin" })).toHaveAttribute(
      "aria-current",
      "page",
    );
  });

  it("shows the pending badge with an accessible name, only when there is something pending", () => {
    const { unmount } = render(Sidebar);
    expect(screen.queryByTestId("pending-badge")).toBeNull();
    unmount();
    live.pending = 4;
    render(Sidebar);
    expect(screen.getByTestId("pending-badge")).toHaveTextContent(
      "4 4 pending",
    );
    expect(
      screen.getByRole("link", { name: "Inbox 4 pending" }),
    ).toBeInTheDocument();
  });

  it("has no theme switch: the theme is chosen in Settings, Appearance", () => {
    render(Sidebar);
    expect(screen.queryByRole("radio", { name: "Dark" })).toBeNull();
    expect(screen.queryByLabelText("Colour theme")).toBeNull();
  });

  it("has no icons: the sections are words, with counts where there is something to count", () => {
    const { container } = render(Sidebar);
    expect(container.querySelector("nav svg")).toBeNull();
  });

  it("counts the workspaces and how many run, once the list is read", () => {
    const { unmount } = render(Sidebar);
    expect(screen.queryByTestId("workspaces-count")).toBeNull();
    unmount();
    workspaces.status = "ready";
    workspaces.list = [
      { id: "a", status: "running" },
      { id: "b", status: "stopped" },
    ] as never;
    const view = render(Sidebar);
    expect(screen.getByTestId("workspaces-count")).toHaveTextContent(
      "2 \u00b7 1 running",
    );
    view.unmount();
    workspaces.list = [{ id: "b", status: "stopped" }] as never;
    render(Sidebar);
    expect(screen.getByTestId("workspaces-count")).toHaveTextContent(/^1$/);
  });
});

describe("root layout", () => {
  it("renders the skip link, nav and page, applies the stored theme and starts the live state", () => {
    localStorage.setItem("puddle.theme", "light");
    const { unmount } = render(Layout, { children: (() => {}) as never });
    expect(
      screen.getByRole("link", { name: "Skip to content" }),
    ).toHaveAttribute("href", "#main");
    expect(screen.getByRole("main")).toHaveAttribute("id", "main");
    expect(document.documentElement.dataset["theme"]).toBe("light");
    expect(theme.choice).toBe("light");
    expect(live.start).toHaveBeenCalledTimes(1);
    expect(health.start).toHaveBeenCalledTimes(1);
    // The sidebar asks once whether there is an admin screen to list.
    expect(admin.probe).toHaveBeenCalledTimes(1);
    // The workspace list (the sidebar counts it), the notice watcher, the build guard, the tab's notifications and the waiting strip each listen to the shell…
    expect(live.subscribe).toHaveBeenCalledTimes(5);
    expect(screen.getByRole("region", { name: "Notices" })).toBeInTheDocument();
    expect(document.title).toBe("Inbox - Puddle");
    unmount();
  });

  it("explains a refused or missing service in a status message", () => {
    live.problem = "unauthorized";
    const { unmount } = render(Layout, { children: (() => {}) as never });
    expect(screen.getByRole("status")).toHaveTextContent(/can't sign in/);
    unmount();
    live.problem = "unreachable";
    render(Layout, { children: (() => {}) as never });
    expect(screen.getByRole("status")).toHaveTextContent(/isn't answering/);
  });

  it("names an erroring service and a paused event stream", () => {
    live.problem = "failing";
    live.problemDetail = "Puddle's service hit an error (status 500).";
    const { unmount } = render(Layout, { children: (() => {}) as never });
    expect(screen.getByRole("status")).toHaveTextContent(
      "Puddle's service hit an error (status 500). Retrying.",
    );
    unmount();
    live.problem = null;
    live.streamError = "the event stream answered 500";
    render(Layout, { children: (() => {}) as never });
    expect(screen.getByRole("status")).toHaveTextContent(
      /Live updates paused: the event stream answered 500/,
    );
  });

  it("says a refused event stream stopped for good, with the service's reason and what to do", () => {
    live.stream = "refused";
    live.streamRefusal = {
      reason:
        "the service refused the event stream: requests from this origin are not allowed (status 403)",
      advice:
        "Open Puddle from its own app window or tray icon, not from another address.",
    };
    render(Layout, { children: (() => {}) as never });
    expect(screen.getByRole("status")).toHaveTextContent(
      "Live updates stopped: the service refused the event stream: requests from this origin are not allowed (status 403). Open Puddle from its own app window or tray icon, not from another address.",
    );
  });

  it("leaves the sidebar out of the first-run flow and names its step in the title", () => {
    url.pathname = "/welcome/check";
    render(Layout, { children: (() => {}) as never });
    expect(
      screen.queryByRole("navigation", { name: "Main" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("main")).toBeInTheDocument();
    expect(document.title).toBe("System check - Puddle");
  });

  it("puts the pending count in the document title", () => {
    live.pending = 2;
    render(Layout, { children: (() => {}) as never });
    expect(document.title).toBe("Inbox (2) - Puddle");
  });
});

describe("root layout and signing in", () => {
  it("shows a sign-in page and starts nothing until the browser is signed in", async () => {
    delete (globalThis as { __PUDDLE__?: unknown }).__PUDDLE__;
    const start = vi.spyOn(session, "start").mockResolvedValue();
    session.mode = "signed-out";
    render(Layout, { children: (() => {}) as never });
    expect(start).toHaveBeenCalledOnce();
    expect(
      screen.getByRole("heading", { name: "Sign in to Puddle" }),
    ).toBeVisible();
    expect(screen.queryByRole("navigation", { name: "Main" })).toBeNull();
    expect(live.start).not.toHaveBeenCalled();
    expect(health.start).not.toHaveBeenCalled();
    // Signed in: the app loads and its reads start.
    session.mode = "signed-in";
    await vi.waitFor(() => expect(live.start).toHaveBeenCalledTimes(1));
    expect(screen.getByRole("navigation", { name: "Main" })).toBeVisible();
    expect(health.start).toHaveBeenCalledTimes(1);
  });

  it("says it is loading while it asks the service, and stops its reads when signed out", async () => {
    const stop = vi.fn();
    live.start.mockReturnValueOnce(stop);
    vi.spyOn(session, "start").mockResolvedValue();
    session.mode = "checking";
    render(Layout, { children: (() => {}) as never });
    expect(screen.getByRole("status")).toHaveTextContent("Loading.");
    session.mode = "signed-in";
    await vi.waitFor(() => expect(live.start).toHaveBeenCalledTimes(1));
    session.mode = "signed-out";
    await vi.waitFor(() => expect(stop).toHaveBeenCalledOnce());
    expect(
      screen.getByRole("heading", { name: "Sign in to Puddle" }),
    ).toBeVisible();
  });

  it("asks for a new token when a signed-in browser's request or stream is refused", async () => {
    const recover = vi.spyOn(session, "recover").mockResolvedValue(true);
    vi.spyOn(session, "start").mockResolvedValue();
    session.mode = "signed-in";
    live.problem = "unauthorized";
    render(Layout, { children: (() => {}) as never });
    await vi.waitFor(() => expect(recover).toHaveBeenCalled());
    await vi.waitFor(() => expect(live.reopenStream).toHaveBeenCalledTimes(1));
    live.problem = null;
    live.stream = "refused";
    recover.mockClear();
    cleanup();
    render(Layout, { children: (() => {}) as never });
    await vi.waitFor(() => expect(recover).toHaveBeenCalled());
  });

  it("leaves a desktop window that is refused to say so, with nothing to recover", () => {
    const recover = vi.spyOn(session, "recover");
    live.problem = "unauthorized";
    render(Layout, { children: (() => {}) as never });
    expect(recover).not.toHaveBeenCalled();
  });

  it("shows who is signed in and signs out from the sidebar", async () => {
    session.mode = "signed-in";
    session.user = { id: 1, name: "Tijs", role: "owner" };
    const signOut = vi.spyOn(session, "signOut").mockResolvedValue();
    render(Sidebar);
    expect(screen.getByText("Tijs")).toBeVisible();
    await fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
    expect(signOut).toHaveBeenCalledOnce();
    session.user = null;
  });

  it("shows the version faintly at the foot, linking to the repository", () => {
    about.version = "0.1.0";
    about.commit = "0123456ab";
    render(Sidebar);
    const link = screen.getByTestId("sidebar-version");
    expect(link).toHaveTextContent("Puddle 0.1.0");
    expect(link).toHaveAttribute("href", "https://github.com/PuddleHQ/puddle");
  });

  it("says dev for a build that was not stamped, and just Puddle before the host answers", () => {
    render(Sidebar);
    expect(screen.getByTestId("sidebar-version")).toHaveTextContent(/^Puddle$/);
    about.version = "0.0.0";
    about.commit = "dev";
    flushSync();
    expect(screen.getByTestId("sidebar-version")).toHaveTextContent(
      "Puddle dev",
    );
  });

  it("opens About from the info button with the maker, version and commit, and copies them", async () => {
    about.version = "0.1.0";
    about.commit = "0123456ab";
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    render(Sidebar);
    await fireEvent.click(screen.getByRole("button", { name: "About Puddle" }));
    const dialog = await screen.findByRole("dialog", { name: "About Puddle" });
    expect(dialog).toHaveTextContent("Puddle is made by Tijs van Kampen.");
    expect(within(dialog).getByTestId("about-version")).toHaveTextContent(
      "0.1.0",
    );
    expect(within(dialog).getByTestId("about-commit")).toHaveTextContent(
      "0123456ab",
    );
    expect(
      within(dialog).getByRole("link", {
        name: "https://github.com/PuddleHQ/puddle",
      }),
    ).toBeVisible();
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Copy version and commit" }),
    );
    expect(writeText).toHaveBeenCalledWith("Puddle 0.1.0 (commit 0123456ab)");
    expect(
      await within(dialog).findByRole("button", { name: "Copied" }),
    ).toBeVisible();
    await fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await fireEvent.click(screen.getByRole("button", { name: "About Puddle" }));
    const again = await screen.findByRole("dialog", { name: "About Puddle" });
    expect(
      within(again).getByRole("button", { name: "Copy version and commit" }),
    ).toBeVisible();
    await fireEvent.click(within(again).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("shows unknown in About while the version cannot be read, and a refused copy stays quiet", async () => {
    Object.defineProperty(navigator, "clipboard", {
      value: {
        writeText: vi.fn(async () => {
          throw new Error("denied");
        }),
      },
      configurable: true,
    });
    render(Sidebar);
    await fireEvent.click(screen.getByRole("button", { name: "About Puddle" }));
    const dialog = await screen.findByRole("dialog", { name: "About Puddle" });
    expect(within(dialog).getByTestId("about-version")).toHaveTextContent(
      "unknown",
    );
    await fireEvent.click(
      within(dialog).getByRole("button", { name: "Copy version and commit" }),
    );
    expect(
      within(dialog).getByRole("button", { name: "Copy version and commit" }),
    ).toBeVisible();
  });

  it("shows nobody in the desktop window", () => {
    render(Sidebar);
    expect(screen.queryByRole("button", { name: "Sign out" })).toBeNull();
  });
});

describe("pages", () => {
  it("the app renders in the browser only", () => {
    expect({ ssr, prerender }).toEqual({ ssr: false, prerender: false });
  });

  it("the error page tells a 404 from another failure", () => {
    render(ErrorPage);
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(
      "Page not found",
    );
  });
});
