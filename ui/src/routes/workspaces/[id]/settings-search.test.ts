// SPDX-License-Identifier: AGPL-3.0-or-later
import { cleanup, render, screen } from "@testing-library/svelte";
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

import WorkspaceSettingsTable, {
  type Part,
} from "#lib/components/WorkspaceSettingsTable.svelte";
import { WORKSPACE_SETTINGS } from "#lib/workspaces/settings-search.ts";
import { installReset, load } from "./detail-setup.ts";

const { api, workspace } = h;

installReset();

const PARTS: Part[] = ["general", "credentials", "editor", "network", "ports"];

/** Draws one part of the table with the optional rows on (tools, a root disk), once it has loaded. */
async function drawPart(part: Part) {
  api.globalMise = true;
  api.list = [
    workspace("demo", {
      id: "w-demo",
      status: "stopped",
      root_disk_size_mib: 4096,
      root_disk_used_mib: 100,
    }),
  ];
  await load();
  render(WorkspaceSettingsTable, { part });
  await vi.waitFor(() =>
    expect(document.querySelector("table")).not.toBeNull(),
  );
}

// What a part draws that a search result can land on: a row, a card or a line of Details.
const LANDING =
  "table tr[id], table section[id], table dl > div[id], table select[id^='ws-']";

describe("every setting of a workspace is reachable by search", () => {
  for (const part of PARTS) {
    it(`has each indexed setting of ${part} on its page, and each row of the page in the index`, async () => {
      await drawPart(part);
      const indexed = WORKSPACE_SETTINGS.filter((s) => s.part === part).map(
        (s) => s.id,
      );
      const drawn = Array.from(document.querySelectorAll(LANDING)).map(
        (el) => el.id,
      );
      expect(indexed.filter((id) => !drawn.includes(id))).toEqual([]);
      expect(drawn.filter((id) => !indexed.includes(id))).toEqual([]);
      expect(drawn.length).toBeGreaterThan(0);
      cleanup();
    });
  }

  it("has a data-setting row of every part in the index", async () => {
    const ids = new Set(WORKSPACE_SETTINGS.map((s) => s.id));
    for (const part of PARTS) {
      await drawPart(part);
      for (const row of document.querySelectorAll("tr[data-setting]")) {
        expect(ids.has(row.id), row.id).toBe(true);
      }
      cleanup();
    }
  });
});

describe("landing on a setting", () => {
  it("focuses the control a hash names", async () => {
    url.pathname = "/workspaces/w-demo/settings#ws-memory";
    await drawPart("general");
    await vi.waitFor(() =>
      expect(document.activeElement).toBe(screen.getByLabelText("Memory")),
    );
  });

  it("opens Details for a result inside it, and focuses that line", async () => {
    url.pathname = "/workspaces/w-demo/settings#ws-image";
    await drawPart("general");
    const details = document.getElementById("details") as HTMLDetailsElement;
    await vi.waitFor(() => expect(details.open).toBe(true));
    expect(document.activeElement?.id).toBe("ws-image");
  });

  it("ignores a hash that is not a setting of this page", async () => {
    url.pathname = "/workspaces/w-demo/settings#ws-clipboard";
    await drawPart("general");
    expect(document.activeElement).toBe(document.body);
  });
});
