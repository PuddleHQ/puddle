// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from "vitest";
import {
  FAKE_EFFECTIVE_LIMITS,
  FakeSettings,
} from "#lib/testing/fake-settings.ts";
import { EMPTY_DRAFT, restartNames, savePatch } from "./draft.ts";
import { bodyFrom, type GlobalView } from "./model.ts";

describe("the draft", () => {
  it("names only the changed settings that need a restart, once each", () => {
    expect(
      restartNames({ ...EMPTY_DRAFT, layer: { zoom_hotkeys: false } }),
    ).toEqual([]);
    expect(
      restartNames({
        ...EMPTY_DRAFT,
        layer: { memory: 4096, capture_logins: false },
      }),
    ).toEqual(["Default memory", "Login capture"]);
  });
});

describe("the change a save sends", () => {
  const view = (): GlobalView => {
    const fake = new FakeSettings();
    fake.layer.local_toggles.loopback = true;
    return {
      effective: {} as GlobalView["effective"],
      ui: fake.ui,
      unknown_fields: [],
      revision: fake.revision(),
      vscode_server: fake.vscode,
      tools: fake.tools,
      mise_available: true,
      limits: fake.limits,
      effective_limits: FAKE_EFFECTIVE_LIMITS,
      workspace_defaults: fake.layer,
    };
  };

  it("adds a changed category to the stored ones when the save is sent", () => {
    const d = { ...EMPTY_DRAFT, toggles: { private: true } };
    const patch = savePatch(d);
    expect(patch.toggles).toEqual({ private: true });
    expect(
      bodyFrom(view(), patch).workspace_defaults.local_toggles,
    ).toMatchObject({
      loopback: true,
      private: true,
      metadata: null,
    });
  });

  it("sends the global mise switch only when it was changed", () => {
    const on = { ...EMPTY_DRAFT, tools: { mise: false } };
    expect(savePatch(on).tools).toEqual({ mise: false });
    expect(bodyFrom(view(), savePatch(on)).tools).toEqual({
      mise: false,
    });
    expect(bodyFrom(view()).tools).toEqual({ mise: null });
  });

  it("keeps the stored categories when none changed", () => {
    expect(
      bodyFrom(view(), savePatch(EMPTY_DRAFT)).workspace_defaults.local_toggles,
    ).toEqual(view().workspace_defaults.local_toggles);
  });
});
