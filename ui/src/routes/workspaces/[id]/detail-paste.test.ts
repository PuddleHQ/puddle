// SPDX-License-Identifier: AGPL-3.0-or-later
// A Ctrl+V of files on the workspace page: the overview and the terminal take them, other tabs and
// a paste of text do not, and a stopped workspace is told to start first.
import { render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";

const { h, url, goto } = await vi.hoisted(() => import("./detail-harness.ts"));
vi.mock("$app/state", () => ({
  page: {
    get url() {
      return new URL(`http://127.0.0.1${url.pathname}`);
    },
    get params() {
      return { id: url.id };
    },
  },
}));
vi.mock("$app/navigation", () => ({ goto }));
vi.mock("#lib/stores/pending.svelte.ts", async (original) =>
  (await import("./detail-harness.ts")).pendingMock(await original()),
);
vi.mock("#lib/stores/workspaces.svelte.ts", async (original) =>
  (await import("./detail-harness.ts")).workspacesMock(await original()),
);
vi.mock("#lib/stores/rules.svelte.ts", async (original) =>
  (await import("./detail-harness.ts")).rulesMock(await original()),
);
vi.mock("#lib/stores/request-rules.svelte.ts", async (original) =>
  (await import("./detail-harness.ts")).requestRulesMock(await original()),
);
vi.mock("#lib/api/client.ts", () => ({ api: h.api }));

import { toasts } from "#lib/stores/toasts.svelte.ts";
import Overview from "./+page.svelte";
import LayoutHost from "./LayoutHost.svelte";
import { installReset, load } from "./detail-setup.ts";

const { api, workspace } = h;

installReset();

/** A paste event carrying `files` (jsdom has no ClipboardEvent with data). */
function paste(files: File[]): Event {
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", { value: { files } });
  window.dispatchEvent(event);
  return event;
}

const uploads = () => api.calls.filter((c) => c.includes("/uploads/"));

describe("pasting files on the workspace page", () => {
  it("uploads each file of a paste on the overview and says where it went", async () => {
    await load();
    render(LayoutHost, { Page: Overview });
    await screen.findByRole("heading", { name: "demo" });
    const event = paste([new File(["a"], "a.txt"), new File(["b"], "b.txt")]);
    expect(event.defaultPrevented).toBe(true);
    await vi.waitFor(() => expect(toasts.items).toHaveLength(2));
    expect(uploads()).toEqual([
      "POST /api/workspaces/{id}/uploads/{name}",
      "POST /api/workspaces/{id}/uploads/{name}",
    ]);
    expect(toasts.items.map((t) => t.message)).toEqual([
      "Uploaded a.txt to /workspace/uploads/a.txt",
      "Uploaded b.txt to /workspace/uploads/b.txt",
    ]);
  });

  it("takes the terminal tab's paste too", async () => {
    url.pathname = "/workspaces/w-demo/terminal";
    await load();
    render(LayoutHost, { Page: Overview });
    await screen.findByRole("heading", { name: "demo" });
    paste([new File(["a"], "a.txt")]);
    await vi.waitFor(() => expect(toasts.items).toHaveLength(1));
  });

  it("leaves a paste of text alone", async () => {
    await load();
    render(LayoutHost, { Page: Overview });
    await screen.findByRole("heading", { name: "demo" });
    expect(paste([]).defaultPrevented).toBe(false);
  });

  it("leaves a paste on another tab alone", async () => {
    url.pathname = "/workspaces/w-demo/git";
    await load();
    render(LayoutHost, { Page: Overview });
    await screen.findByRole("heading", { name: "demo" });
    expect(paste([new File(["a"], "a.txt")]).defaultPrevented).toBe(false);
    expect(uploads()).toEqual([]);
  });

  it("tells the user to start a stopped workspace and uploads nothing", async () => {
    api.list = [workspace("demo", { status: "stopped" })];
    await load();
    render(LayoutHost, { Page: Overview });
    await screen.findByRole("heading", { name: "demo" });
    expect(paste([new File(["a"], "a.txt")]).defaultPrevented).toBe(true);
    expect(toasts.items.map((t) => t.message)).toEqual([
      "Start the workspace to paste files into it.",
    ]);
    expect(uploads()).toEqual([]);
  });
});
