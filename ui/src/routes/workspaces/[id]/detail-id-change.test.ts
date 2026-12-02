// SPDX-License-Identifier: AGPL-3.0-or-later
import { fireEvent, render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";

const { h, url, goto } = await vi.hoisted(() => import("./detail-harness.ts"));
vi.mock("$app/state", async () => {
  const { navigations } = await import("./detail-navigation.ts");
  return {
    page: {
      get url() {
        return new URL(`http://127.0.0.1${url.pathname}`);
      },
      get params() {
        navigations.get("n");
        return { id: url.id };
      },
    },
  };
});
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

import Overview from "./+page.svelte";
import LayoutHost from "./LayoutHost.svelte";
import Settings from "./settings/+page.svelte";
import { installReset, load } from "./detail-setup.ts";
import { navigate } from "./detail-navigation.ts";

const { api, workspace } = h;

installReset();

const port = {
  guest_port: 3000,
  host_port: 3000,
  forwarded: true,
  pinned: false,
  listening: true,
  problem: null,
};

describe("a move to another workspace under the open page", () => {
  it("shows nothing of the previous workspace's ports while the new answer is out", async () => {
    api.list = [
      workspace("demo", { status: "running" }),
      workspace("other", { status: "running" }),
    ];
    const real = api.GET;
    let release: () => void = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    api.GET = (async (...args: Parameters<typeof real>) => {
      if (args[0] === "/api/workspaces/{id}/ports") {
        const id = (args[1] as { params: { path: { id: string } } }).params.path
          .id;
        if (id !== "w-demo") await held;
        return {
          data: { running: true, ports: id === "w-demo" ? [port] : [] },
        };
      }
      return real(...args);
    }) as typeof real;
    try {
      await load();
      render(LayoutHost, { Page: Overview });
      await screen.findByRole("heading", { name: "Serving now" });
      navigate("w-other");
      await screen.findByRole("heading", { name: "other" });
      expect(screen.queryByRole("heading", { name: "Serving now" })).toBeNull();
      release();
    } finally {
      release();
      api.GET = real;
    }
  });

  it("drops the previous workspace's saved-memory hint", async () => {
    api.list = [workspace("demo", { status: "running" }), workspace("other")];
    await load();
    render(LayoutHost, { Page: Settings });
    const memory = (await screen.findByLabelText(
      "Memory",
    )) as HTMLSelectElement;
    await fireEvent.change(memory, { target: { value: "16384" } });
    const hint = "The new memory applies the next time the workspace starts.";
    expect(await screen.findByText(hint)).toBeInTheDocument();
    navigate("w-other");
    await screen.findByRole("heading", { name: "other" });
    await screen.findByLabelText("Memory");
    expect(screen.queryByText(hint)).toBeNull();
    expect(screen.queryByText("Memory saved.")).toBeNull();
  });
});
